// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What a picture or a film shows, in numbers: how bright, which tints, which colours, what is sharp, how large its spots of
//! light are and which way it is smeared. So that a scene is matched to a real picture by measuring, not by guessing.
//!
//! [`load`] reads it, [`Look::of`] measures it, [`Look::text`] says it, [`against`] says what a render does otherwise and what
//! would move it. What cannot be measured is left out. Everything runs on the processor.
use crate::photo;
use rayon::prelude::*;
use std::path::Path;
use std::process::Command;

/// Width a picture is measured at: sharpness depends on it. Smaller ones stay as they are.
pub const WIDE: usize = 960;
/// Pictures taken from a film.
const TAKES: usize = 24;

/// One picture, sRGB as it is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

/// What of a film is looked at: all of it, one moment, or a stretch, in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct At(pub Option<(f64, f64)>);

impl At {
    /// ```
    /// use kiln_io::seen::At;
    /// assert_eq!(At::parse("3.5").unwrap(), At(Some((3.5, 3.5))));
    /// assert_eq!(At::parse("4..7.6").unwrap(), At(Some((4.0, 7.6))));
    /// assert!(At::parse("7..4").is_err() && At::parse("soon").is_err());
    /// ```
    pub fn parse(t: &str) -> Result<At, String> {
        let n = |t: &str| t.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0);
        let (a, b) = t.split_once("..").unwrap_or((t, t));
        match (n(a), n(b)) {
            (Some(a), Some(b)) if a <= b => Ok(At(Some((a, b)))),
            _ => Err(format!("at={t}: seconds, as at=3.5, or a stretch, as at=4..7.6")),
        }
    }
}

/// The pictures of a file: one for a picture or a moment, up to 24 spread over a film or a stretch of it. At most [`WIDE`] wide,
/// the bars around a film cut off ([`window`]).
pub fn load(path: &Path, at: At) -> Result<Vec<Shown>, String> {
    Ok(load_in(path, at, None)?.0)
}

/// A photo in its own pixels, upright. A cut-out stands on black, as the renderers write it.
pub fn whole(path: &Path) -> Result<Shown, String> {
    let bad = |e: String| format!("{}: {e}", path.display());
    let p = photo::open(&std::fs::read(path).map_err(|e| bad(e.to_string()))?).map_err(bad)?;
    let px = p.px.iter().map(|c| [0, 1, 2].map(|k| (u32::from(c[k]) * u32::from(c[3]) / 255) as u8)).collect();
    Ok(Shown { w: p.w, h: p.h, px })
}

/// The same, and which part of the frame they are: `win`, or what [`window`] finds.
pub fn load_in(path: &Path, at: At, win: Option<[f64; 4]>) -> Result<(Vec<Shown>, [f64; 4]), String> {
    let name = path.display();
    let film = path.to_str().is_some_and(crate::pano::film);
    let mut all = if film {
        frames(path, at)?
    } else {
        if at.0.is_some() {
            return Err(format!("at= is a second of a film, and {name} is a picture"));
        }
        vec![whole(path)?.fit(WIDE)]
    };
    let win = win.unwrap_or_else(|| window(&all));
    if win != WHOLE {
        all.iter_mut().for_each(|s| *s = s.cut(win));
    }
    if all.iter().any(|s| s.w < 64 || s.h < 36) {
        return Err(format!("{name} is too small to measure (under 64x36)"));
    }
    Ok((all, win))
}

/// All of a frame, as [`window`] says it.
pub const WHOLE: [f64; 4] = [0.0, 0.0, 1.0, 1.0];

/// Which part of its frame a film fills: x and y of its corner, its width and its height, in parts of the frame's. A wide film in the
/// tall frame of a telephone has bars above and below, a tall one in a wide frame has them beside it: of one colour, and often with
/// words on them. `all`: pictures from all over the film, of one size. A few pictures of one moment say less: only two black bars of
/// one height, with nothing on them, are cut off then.
pub fn window(all: &[Shown]) -> [f64; 4] {
    let (w, h) = all.first().map_or((1, 1), |s| (s.w, s.h));
    let part = |[x0, x1]: [usize; 2], [y0, y1]: [usize; 2]| {
        let (w, h) = (w as f64, h as f64);
        [x0 as f64 / w, y0 as f64 / h, (x1 - x0) as f64 / w, (y1 - y0) as f64 / h]
    };
    if all.iter().any(|s| (s.w, s.h) != (w, h)) {
        return WHOLE;
    }
    if all.len() < 8 {
        let bar = all.iter().map(Shown::bars).min().unwrap_or(0);
        return part([0, w], [bar, h - bar]);
    }
    let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|k| a[k].abs_diff(b[k]) <= 18);
    // the colour of the bars: what one edge of the frame has all along, in nearly all pictures (the last may be a card that fills it)
    let flat = |at: Vec<usize>| {
        let c = [0, 1, 2].map(|k| {
            let mut v: Vec<u8> = all.iter().flat_map(|s| at.iter().map(|i| s.px[*i][k])).collect();
            let half = v.len() / 2;
            *v.select_nth_unstable(half).1
        });
        let same = |s: &&Shown| at.iter().filter(|i| near(s.px[**i], c)).count() * 10 >= at.len() * 9;
        (all.iter().filter(same).count() * 5 >= all.len() * 4).then_some(c)
    };
    let edges = [(0..w).collect(), ((h - 1) * w..h * w).collect(), (0..h).map(|y| y * w).collect(), (0..h).map(|y| y * w + w - 1).collect()];
    let Some(bar) = edges.into_iter().find_map(flat) else { return WHOLE };
    // what is something else in a fifth of the pictures: a film, dark as it may be, and the words
    let least = all.len() / 5;
    let other: Vec<bool> = (0..w * h).into_par_iter().map(|i| all.iter().filter(|s| !near(s.px[i], bar)).take(least).count() == least).collect();
    let share = |n: usize, of: usize| n as f32 / of as f32;
    let rows: Vec<f32> = other.chunks_exact(w).map(|r| share(r.iter().filter(|x| **x).count(), w)).collect();
    let Some([y0, y1]) = filled(&rows) else { return WHOLE };
    let cols: Vec<f32> = (0..w).map(|x| share((y0..y1).filter(|y| other[y * w + x]).count(), y1 - y0)).collect();
    let Some(x) = filled(&cols) else { return WHOLE };
    let win = part(x, [y0, y1]);
    // bars lie at two sides: what has room all around is a thing in front of one colour
    let (long, short) = (win[2].max(win[3]), win[2].min(win[3]));
    if long < 0.85 || !(0.2..0.97).contains(&short) { WHOLE } else { win }
}

/// From which line to which a film goes, out of how much of each line is something else than the bars.
fn filled(lines: &[f32]) -> Option<[usize; 2]> {
    let n = lines.len();
    // the largest block of lines with anything on them; words on a bar are blocks of their own
    let (mut best, mut at) = ((0.0, 0, 0), (0.0, 0));
    for (i, x) in lines.iter().chain([&0.0]).enumerate() {
        if *x > 0.05 {
            at.0 += x;
            continue;
        }
        if at.0 > best.0 {
            best = (at.0, at.1, i);
        }
        at = (0.0, i + 1);
    }
    let (_, a, b) = best;
    // a film begins and ends with a full line, and has a bar on both sides. Things are ragged, and a flat sky lies on one side only
    let full = |v: &[f32]| v.iter().any(|x| *x > 0.4);
    if a > 0 && b < n && b - a > 8 && full(&lines[a..a + 3]) && full(&lines[b - 3..b]) {
        return Some([a + 1, b - 1]);
    }
    // from edge to edge, maybe with dark corners
    let some = |i: &usize| lines[*i] > 0.05;
    let long = (0..n).rfind(some)? + 1 - (0..n).find(some)?;
    (long as f32 > 0.85 * n as f32).then_some([0, n])
}

/// [`window`] of a film that is `long` seconds: 16 moments of it say it.
pub fn window_in(path: &Path, long: f64) -> [f64; 4] {
    let yuv = crate::pano::unsaid(path);
    // sixteen at the same time, so each with one thread
    let one = |i: i32| grab(path, yuv, long * (f64::from(i) + 0.5) / 16.0, 0.0, &["-threads", "1"]).ok()?.pop();
    let mut all: Vec<Shown> = (0..16).into_par_iter().filter_map(one).collect();
    lit(&mut all);
    window(&all)
}

fn frames(path: &Path, at: At) -> Result<Vec<Shown>, String> {
    let name = path.display();
    if !path.exists() {
        return Err(format!("{name}: there is no such file"));
    }
    let o = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"]).arg(path).output();
    let o = o.map_err(|e| format!("ffmpeg reads a film, and it does not start: {e}"))?;
    let long: f64 = String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(0.0);
    let (a, b) = at.0.unwrap_or((0.0, long));
    if long > 0.0 && a >= long {
        return Err(format!("at={a}: {name} is {long:.1} s long"));
    }
    let mut all = grab(path, crate::pano::unsaid(path), a, b.min(if long > 0.0 { long } else { b }) - a, &[])?;
    lit(&mut all);
    Ok(all)
}

/// The picture at second `a`, or up to [`TAKES`] of the `span` seconds after it. `yuv`: [`crate::pano::unsaid`]; `how`: words for ffmpeg.
fn grab(path: &Path, yuv: Option<&str>, a: f64, span: f64, how: &[&str]) -> Result<Vec<Shown>, String> {
    let name = path.display();
    let from = yuv.map_or(String::new(), |m| format!("in_color_matrix={m}:"));
    let size = format!("scale='min({WIDE},iw)':-2:flags=area:{from}out_range=full,format=rgb24");
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin"]).args(how).args(["-ss", &a.to_string(), "-i"]).arg(path).arg("-an");
    let n = if span > 0.0 {
        let every = (span / TAKES as f64).max(1.0 / 24.0);
        c.args(["-t", &span.to_string(), "-vf", &format!("fps={:.6},{size}", 1.0 / every)]);
        TAKES
    } else {
        c.args(["-vf", &size]);
        1
    };
    let o = c.args(["-frames:v", &n.to_string(), "-f", "image2pipe", "-c:v", "ppm", "-"]).output();
    let o = o.map_err(|e| format!("ffmpeg reads a film, and it does not start: {e}"))?;
    let mut all = vec![];
    let mut b = &o.stdout[..];
    while let Some((s, rest)) = ppm(b) {
        all.push(s);
        b = rest;
    }
    if all.is_empty() {
        let e = String::from_utf8_lossy(&o.stderr);
        return Err(format!("{name}: {}", e.lines().last().unwrap_or("there is no picture at that second")));
    }
    Ok(all)
}

/// Without the dark ones, if there are others: a blink or a cut to black says nothing about the look.
fn lit(all: &mut Vec<Shown>) {
    let lit = |s: &Shown| s.px.iter().step_by(37).filter(|c| c.iter().any(|x| *x > 24)).count() * 37 * 20 > s.px.len();
    if all.iter().any(lit) {
        all.retain(lit);
    }
}

fn ppm(b: &[u8]) -> Option<(Shown, &[u8])> {
    let head = b.iter().enumerate().filter(|x| *x.1 == b'\n').nth(2)?.0;
    let mut w = std::str::from_utf8(&b[..head]).ok()?.split_ascii_whitespace();
    if w.next() != Some("P6") {
        return None;
    }
    let (w, h): (usize, usize) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
    let (px, rest) = b[head + 1..].split_at_checked(w * h * 3)?;
    Some((Shown { w, h, px: px.as_chunks::<3>().0.to_vec() }, rest))
}

impl Shown {
    /// At most `wide` pixels wide, each one the mean of those it stands for.
    pub fn fit(self, wide: usize) -> Shown {
        if self.w <= wide {
            return self;
        }
        let (w, h) = (wide, (self.h * wide).div_ceil(self.w).max(1));
        let (sx, sy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let part = |i: usize, s: f32, most: usize| {
            let (a, b) = (i as f32 * s, ((i + 1) as f32 * s).min(most as f32));
            (a as usize..(b.ceil() as usize).min(most)).map(move |k| (k, (b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0)))
        };
        let px = (0..w * h).into_par_iter().map(|i| {
            let (mut sum, mut n) = ([0.0f32; 3], 0.0);
            for (y, py) in part(i / w, sy, self.h) {
                for (x, px) in part(i % w, sx, self.w) {
                    let c = self.px[y * self.w + x];
                    (0..3).for_each(|k| sum[k] += f32::from(c[k]) * px * py);
                    n += px * py;
                }
            }
            sum.map(|s| (s / n.max(1e-6)).round() as u8)
        });
        Shown { w, h, px: px.collect() }
    }

    /// The part of it that [`window`] says.
    pub fn cut(&self, [x, y, w, h]: [f64; 4]) -> Shown {
        let at = |a: f64, long: f64, n: usize| {
            let from = ((a * n as f64).round() as usize).min(n - 1);
            (from, ((long * n as f64).round() as usize).clamp(1, n - from))
        };
        let ((x, w), (y, h)) = (at(x, w, self.w), at(y, h, self.h));
        Shown { w, h, px: (y..y + h).flat_map(|r| &self.px[r * self.w + x..][..w]).copied().collect() }
    }

    /// Rows of a black bar at the top that has a twin at the bottom.
    fn bars(&self) -> usize {
        let black = |y: usize| self.px[y * self.w..(y + 1) * self.w].iter().all(|c| c.iter().all(|x| *x <= 18));
        let top = (0..self.h).take_while(|y| black(*y)).count();
        let low = (0..self.h).rev().take_while(|y| black(*y)).count();
        // a night sky is no bar: that has the same height twice
        let bar = top.min(low);
        if top.abs_diff(low) * 50 <= self.h && bar * 50 >= self.h && bar * 3 < self.h { bar } else { 0 }
    }

    fn luma(&self) -> Vec<f32> {
        self.px.iter().map(|c| 0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])).collect()
    }
}

fn lin(x: u8) -> f32 {
    let x = f32::from(x) / 255.0;
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

/// CIE Lab (D65) of a displayed colour: brightness 0..100, green to red, blue to yellow.
///
/// ```
/// let l = kiln_io::seen::lab([255, 255, 255]);
/// assert!((l[0] - 100.0).abs() < 0.1 && l[1].abs() < 0.1 && l[2].abs() < 0.1);
/// let red = kiln_io::seen::lab([255, 0, 0]);
/// assert!((red[0] - 53.2).abs() < 0.3 && (red[1] - 80.1).abs() < 0.3, "{red:?}");
/// ```
pub fn lab(c: [u8; 3]) -> [f32; 3] {
    lab_of(c.map(lin))
}

/// The same from linear sRGB.
pub(crate) fn lab_of(l: [f32; 3]) -> [f32; 3] {
    let f = |x: f32| if x > 0.008856 { x.cbrt() } else { 7.787 * x + 16.0 / 116.0 };
    let x = f((0.4124 * l[0] + 0.3576 * l[1] + 0.1805 * l[2]) / 0.9505);
    let y = f(0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]);
    let z = f((0.0193 * l[0] + 0.1192 * l[1] + 0.9505 * l[2]) / 1.089);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// Which of the 3 x 4 fields of a picture are sharp: `None` where there is no detail to tell by.
#[derive(Clone, Debug, PartialEq)]
pub struct Focus {
    /// Share of the pixels with detail that are sharp.
    pub sharp: f32,
    pub fields: [Option<f32>; 12],
}

/// Round spots of light, as lamps and gaps in leaves make out of focus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spots {
    pub count: usize,
    /// Middle size, as a share of the picture's width.
    pub wide: f32,
}

/// The picture is smeared along a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Streak {
    /// Degrees from level, anticlockwise, 0..180.
    pub angle: f32,
    /// As a share of the picture's width.
    pub long: f32,
}

/// What pictures show.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Brightness (Lab L) under which 1, 10, 50, 90 and 99 % of the picture lie.
    pub bright: [f32; 5],
    /// Mean Lab colour of the dark, the middle and the light parts.
    pub tint: [[f32; 3]; 3],
    /// How strong the colours are (Lab chroma): the mean, and what 95 % stay under.
    pub strength: [f32; 2],
    /// Main colours with their share of the picture, largest first.
    pub colors: Vec<(f32, [u8; 3])>,
    /// Of one picture; of a film with `at=` its middle one.
    pub focus: Option<Focus>,
    pub spots: Option<Spots>,
    pub streak: Option<Streak>,
    /// Pictures it was measured on.
    pub takes: usize,
    /// All of a film without `at=`: sharpness is not measured.
    pub whole: bool,
}

impl Look {
    /// Measures pictures of one look. `whole`: they are spread over a film, so what is sharp in one of them says nothing.
    pub fn of(all: &[Shown], whole: bool) -> Look {
        let total: usize = all.iter().map(|s| s.px.len()).sum();
        let step = (total / 60_000).max(1);
        let px: Vec<[u8; 3]> = all.iter().flat_map(|s| &s.px).step_by(step).copied().collect();
        let labs: Vec<[f32; 3]> = px.iter().map(|c| lab(*c)).collect();
        let mut l: Vec<f32> = labs.iter().map(|c| c[0]).collect();
        l.sort_by(f32::total_cmp);
        let bright = [0.01, 0.1, 0.5, 0.9, 0.99].map(|q| rank(&l, q));
        let mean = |in_: &dyn Fn(f32) -> bool| {
            let (mut s, mut n) = ([0.0f64; 3], 0.0);
            for c in labs.iter().filter(|c| in_(c[0])) {
                (0..3).for_each(|k| s[k] += f64::from(c[k]));
                n += 1.0;
            }
            s.map(|x| (x / f64::max(n, 1.0)) as f32)
        };
        let tint = [
            mean(&|x| x <= bright[1] + 3.0),
            mean(&|x| (x - bright[2]).abs() <= 6.0),
            mean(&|x| x >= bright[3]),
        ];
        let mut c: Vec<f32> = labs.iter().map(|c| c[1].hypot(c[2])).collect();
        c.sort_by(f32::total_cmp);
        let strength = [c.iter().sum::<f32>() / c.len().max(1) as f32, rank(&c, 0.95)];
        let one = all.get(all.len() / 2).filter(|_| !whole);
        Look {
            bright,
            tint,
            strength,
            colors: colors(&px, &labs),
            focus: one.and_then(focus),
            spots: one.and_then(spots),
            streak: one.and_then(streak),
            takes: all.len(),
            whole,
        }
    }
}

fn rank(v: &[f32], q: f32) -> f32 {
    v.get(((v.len().max(1) - 1) as f32 * q).round() as usize).copied().unwrap_or(0.0)
}

/// Six to eight colours that stand for the picture: k-means in Lab, near ones joined.
fn colors(px: &[[u8; 3]], labs: &[[f32; 3]]) -> Vec<(f32, [u8; 3])> {
    let step = (labs.len() / 9000).max(1);
    let at: Vec<usize> = (0..labs.len()).step_by(step).collect();
    let far = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>();
    let Some(first) = at.first() else { return vec![] };
    // starts: each the colour that the ones before it stand for worst, weighted so that a single odd pixel is none
    let mut mid = vec![labs[*first]];
    let mut worst: Vec<f32> = at.iter().map(|i| far(labs[*i], mid[0])).collect();
    while mid.len() < 8 {
        let sum: f32 = worst.iter().sum();
        // the golden share of what is left: the same choice every time
        let mut goal = sum * (mid.len() as f32 * 0.618).fract();
        let Some(k) = worst.iter().position(|w| { goal -= w; goal <= 0.0 && *w > 0.0 }) else { break };
        mid.push(labs[at[k]]);
        let new = labs[at[k]];
        worst.iter_mut().zip(&at).for_each(|(w, i)| *w = w.min(far(labs[*i], new)));
    }
    let nearest = |mid: &[[f32; 3]], c: [f32; 3]| (0..mid.len()).min_by(|a, b| far(mid[*a], c).total_cmp(&far(mid[*b], c))).unwrap_or(0);
    // sums of Lab, of the picture's numbers, and how many
    let mut sums = vec![];
    for _ in 0..16 {
        sums = vec![([0.0f32; 3], [0.0f32; 3], 0.0f32); mid.len()];
        for i in &at {
            let s = &mut sums[nearest(&mid, labs[*i])];
            (0..3).for_each(|k| s.0[k] += labs[*i][k]);
            (0..3).for_each(|k| s.1[k] += f32::from(px[*i][k]));
            s.2 += 1.0;
        }
        for (m, s) in mid.iter_mut().zip(&sums) {
            if s.2 > 0.0 {
                *m = s.0.map(|x| x / s.2);
            }
        }
    }
    let mut all: Vec<_> = sums.into_iter().filter(|s| s.2 > 0.0).collect();
    'join: loop {
        for a in 0..all.len() {
            for b in a + 1..all.len() {
                let m = |s: &([f32; 3], [f32; 3], f32)| s.0.map(|x| x / s.2);
                if far(m(&all[a]), m(&all[b])) < 49.0 {
                    let s = all.remove(b);
                    for k in 0..3 {
                        all[a].0[k] += s.0[k];
                        all[a].1[k] += s.1[k];
                    }
                    all[a].2 += s.2;
                    continue 'join;
                }
            }
        }
        break;
    }
    all.sort_by(|a, b| b.2.total_cmp(&a.2));
    let n = at.len() as f32;
    all.iter().map(|s| (s.2 / n, s.1.map(|x| (x / s.2).round() as u8))).filter(|c| c.0 >= 0.01).collect()
}

/// Gauss with a standard deviation in pixels.
fn soft(v: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil() as usize;
    let k: Vec<f32> = (0..=2 * r).map(|i| (-(i as f32 - r as f32).powi(2) / (2.0 * sigma * sigma)).exp()).collect();
    let all: f32 = k.iter().sum();
    // rows in, columns out: twice gives the picture back upright
    let pass = |v: &[f32], w: usize, h: usize| -> Vec<f32> {
        let rows: Vec<Vec<f32>> = v
            .par_chunks(w)
            .map(|row| (0..w).map(|x| k.iter().enumerate().map(|(i, k)| k * row[(x + i).saturating_sub(r).min(w - 1)]).sum::<f32>() / all).collect())
            .collect();
        (0..w * h).map(|i| rows[i % h][i / h]).collect()
    };
    pass(&pass(v, w, h), h, w)
}

/// Field of a pixel: rows of four.
fn field(i: usize, w: usize, h: usize) -> usize {
    (i / w * 3 / h) * 4 + (i % w) * 4 / w
}

/// Side of a cell of the sharpness map, pixels.
const CELL: usize = 8;

/// How soft the edges are, in pixels (the deviation of a Gauss that would make them so), for cells of 8 x 8; `None` where nothing is
/// drawn. A clean edge has half a pixel, thick leaves half a pixel too much.
///
/// Blurred with 1, 2 and 4 pixels more, the square of what changes from pixel to pixel gets weaker by `((s^2 + 4) / (s^2 + 1))^n` and `((s^2 + 16) /
/// (s^2 + 4))^n`; `n` is another one for edges, lines and grain, and the proportion of the two logarithms is free of it. A smear leaves
/// what runs along it sharp, so the softest direction counts.
fn softness(s: &Shown) -> (usize, Vec<Option<f32>>) {
    let g = s.luma();
    let (cw, ch) = (s.w / CELL, s.h / CELL);
    const WAYS: [(isize, isize); 4] = [(1, 0), (0, 1), (1, 1), (1, -1)];
    let scales = [1.0, 2.0, 4.0].map(|k| {
        let v = soft(&g, s.w, s.h, k);
        WAYS.map(|(dx, dy)| {
            let cells: Vec<f32> = (0..cw * ch)
                .into_par_iter()
                .map(|c| {
                    let mut sum = 0.0;
                    for i in 0..CELL * CELL {
                        let (x, y) = (c % cw * CELL + i % CELL, c / cw * CELL + i / CELL);
                        let at = |x: isize, y: isize| v[y.clamp(0, s.h as isize - 1) as usize * s.w + x.clamp(0, s.w as isize - 1) as usize];
                        sum += (at(x as isize + dx, y as isize + dy) - at(x as isize, y as isize)).powi(2);
                    }
                    sum / (CELL * CELL) as f32 / (dx * dx + dy * dy) as f32
                })
                .collect();
            soft(&cells, cw, ch, 1.4)
        })
    });
    let of = |i: usize| -> Option<f32> {
        let all: f32 = (0..4).map(|w| scales[0][w][i]).sum::<f32>() / 4.0;
        if all < 1.5 * 1.5 {
            return None;
        }
        let q = (0..4).filter(|w| scales[0][*w][i] > 0.3 * all).map(|w| {
            let [a, b, c] = [0, 1, 2].map(|k: usize| scales[k][w][i].max(1e-9));
            (a / b).ln().max(0.0) / (b / c).ln().max(1e-3)
        });
        let q = q.fold(f32::INFINITY, f32::min);
        // the deviation that has this proportion
        let to = |s2: f32| ((s2 + 4.0) / (s2 + 1.0)).ln() / ((s2 + 16.0) / (s2 + 4.0)).ln();
        let (mut lo, mut hi) = (0.0f32, 10.0f32);
        for _ in 0..16 {
            let mid = (lo + hi) / 2.0;
            if to(mid * mid) > q { lo = mid } else { hi = mid }
        }
        Some(lo)
    };
    (cw, (0..cw * ch).map(of).collect())
}

/// Edges up to this soft are sharp, pixels of a picture 960 wide.
const SHARP: f32 = 1.4;

fn focus(s: &Shown) -> Option<Focus> {
    let (w, soft) = softness(s);
    let h = soft.len() / w;
    let most = SHARP * (s.w as f32 / WIDE as f32).max(0.6);
    let mut n = [[0usize; 3]; 12];
    for (i, x) in soft.iter().enumerate() {
        let f = &mut n[field(i, w, h)];
        f[0] += 1;
        f[1] += usize::from(x.is_some());
        f[2] += usize::from(x.is_some_and(|x| x <= most));
    }
    let sum = |k: usize| n.iter().map(|f| f[k]).sum::<usize>() as f32;
    (sum(1) > 0.1 * sum(0)).then(|| Focus {
        sharp: sum(2) / sum(1),
        fields: n.map(|f| (f[1] * 5 > f[0]).then(|| f[2] as f32 / f[1] as f32)),
    })
}

/// Bright round islands that stand clear of what is round them: at least three of about one size.
fn spots(s: &Shown) -> Option<Spots> {
    let g = s.luma();
    let round = soft(&g, s.w, s.h, 0.03 * s.w as f32);
    let on: Vec<bool> = g.iter().zip(&round).map(|(g, r)| *g > 110.0 && *g > r * 1.35 + 18.0).collect();
    // smaller ones are glints
    let least = (0.0085 * s.w as f32).max(5.0);
    let mut seen = vec![false; on.len()];
    let mut sizes = vec![];
    for i in 0..on.len() {
        if !on[i] || seen[i] {
            continue;
        }
        seen[i] = true;
        let (mut todo, mut n) = (vec![i], 0usize);
        let (mut x0, mut y0, mut x1, mut y1) = (s.w, s.h, 0, 0);
        while let Some(i) = todo.pop() {
            let (x, y) = (i % s.w, i / s.w);
            n += 1;
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            let mut go = |ok: bool, j: usize| {
                if ok && on[j] && !std::mem::replace(&mut seen[j], true) {
                    todo.push(j);
                }
            };
            go(x > 0, i.wrapping_sub(1));
            go(x + 1 < s.w, i + 1);
            go(y > 0, i.wrapping_sub(s.w));
            go(y + 1 < s.h, i + s.w);
        }
        let (w, h) = ((x1 + 1 - x0) as f32, (y1 + 1 - y0) as f32);
        let whole = x0 > 0 && y0 > 0 && x1 + 1 < s.w && y1 + 1 < s.h;
        let full = n as f32 / (w * h);
        if whole && w.min(h) >= least && w / h < 1.3 && h / w < 1.3 && (0.68..0.9).contains(&full) {
            // the size of a disc with that many pixels
            sizes.push((n as f32 * 4.0 / std::f32::consts::PI).sqrt());
        }
    }
    sizes.sort_by(f32::total_cmp);
    let mid = rank(&sizes, 0.5);
    let like = sizes.iter().filter(|x| (**x / mid - 1.0).abs() < 0.3).count();
    (like >= 3 && like * 2 >= sizes.len()).then_some(Spots { count: like, wide: mid / s.w as f32 })
}

/// A smear along a line leaves its length in the picture: edges along it come back, upside down, one smear further on (Yitzhaky
/// and Kopeika 1997). Only a clear one is told.
fn streak(s: &Shown) -> Option<Streak> {
    const FAR: usize = 90;
    let g = s.luma();
    let (w, h) = (s.w as f32, s.h as f32);
    let get = |x: f32, y: f32| {
        let (x, y) = (x.clamp(0.0, w - 1.001), y.clamp(0.0, h - 1.001));
        let (i, j, fx, fy) = (x as usize, y as usize, x.fract(), y.fract());
        let at = |i: usize, j: usize| g[j * s.w + i];
        (at(i, j) * (1.0 - fx) + at(i + 1, j) * fx) * (1.0 - fy) + (at(i, j + 1) * (1.0 - fx) + at(i + 1, j + 1) * fx) * fy
    };
    // for a direction: how much changes along it, and where its edges come back
    let along = |deg: f32| {
        let (dx, dy) = (deg.to_radians().cos(), -deg.to_radians().sin());
        let far = (w.hypot(h) / 2.0) as i32;
        let sums: Vec<f64> = (-far / 5..=far / 5)
            .into_par_iter()
            .map(|k| {
                let k = k as f32 * 5.0;
                let line: Vec<f32> = (-far..=far)
                    .filter_map(|t| {
                        let (x, y) = (w / 2.0 + t as f32 * dx - k * dy, h / 2.0 + t as f32 * dy + k * dx);
                        (x >= 1.0 && y >= 1.0 && x < w - 2.0 && y < h - 2.0).then(|| (get(x + dx, y + dy) - get(x, y)).clamp(-24.0, 24.0))
                    })
                    .collect();
                let mut to = vec![0.0f64; FAR + 1];
                if line.len() > 2 * FAR {
                    for (lag, to) in to.iter_mut().enumerate() {
                        *to = line.iter().zip(&line[lag..]).map(|(a, b)| f64::from(a * b)).sum::<f64>() / (line.len() - lag) as f64;
                    }
                }
                to
            })
            .reduce(|| vec![0.0; FAR + 1], |a, b| a.iter().zip(&b).map(|(a, b)| a + b).collect());
        sums
    };
    let all: Vec<Vec<f64>> = (0..18).map(|i| along(i as f32 * 10.0)).collect();
    let mean = all.iter().map(|a| a[0]).sum::<f64>() / 18.0;
    let low = (0..18).min_by(|a, b| all[*a][0].total_cmp(&all[*b][0]))?;
    // a smear takes most of what changes along it
    if mean <= 0.0 || all[low][0] > 0.45 * mean {
        return None;
    }
    let dip = |a: &[f64]| {
        let k = (4..FAR).min_by(|x, y| a[*x].total_cmp(&a[*y])).unwrap_or(4);
        (k, a[k] / a[0].max(1e-9))
    };
    let (angle, k, depth) = (-7..=7)
        .map(|d| {
            let deg = low as f32 * 10.0 + d as f32 * 2.0;
            let (k, v) = dip(&along(deg));
            (deg, k, v)
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))?;
    (depth < -0.2 && k < FAR - 1).then(|| Streak { angle: angle.rem_euclid(180.0), long: k as f32 / w })
}

/// Names a tint: how it leans, or `neutral`.
pub fn lean(c: [f32; 3]) -> String {
    let (a, b) = (c[1], c[2]);
    let strong = a.hypot(b);
    if strong < 3.0 {
        return "neutral".into();
    }
    const HUES: [&str; 8] = ["red", "orange", "yellow", "green", "teal", "blue", "violet", "pink"];
    // Lab hue angles at which the next name begins
    const FROM: [f32; 8] = [15.0, 48.0, 78.0, 112.0, 170.0, 230.0, 295.0, 328.0];
    let deg = b.atan2(a).to_degrees().rem_euclid(360.0);
    let i = FROM.iter().rposition(|f| deg >= *f).unwrap_or(7);
    format!("{} {strong:.0}", HUES[i])
}

const PARTS: [&str; 3] = ["dark", "middle", "light"];

/// Names of the 3 x 4 fields.
pub fn place(i: usize) -> String {
    format!("{} {}", ["upper", "middle", "lower"][i / 4], ["far left", "left", "right", "far right"][i % 4])
}

pub(crate) fn map(f: &Focus) -> String {
    let c = |x: &Option<f32>| match x { None => '?', Some(x) if *x > 0.5 => 'S', Some(x) if *x > 0.15 => 's', _ => '-' };
    f.fields.chunks(4).map(|r| r.iter().map(c).collect::<String>()).collect::<Vec<_>>().join("/")
}

fn list(v: &[f32]) -> String {
    v.iter().map(|x| format!("{x:.0}")).collect::<Vec<_>>().join(" ")
}

impl Look {
    /// It in a few lines.
    pub fn text(&self) -> String {
        let mut out = vec![format!("brightness (0 black, 100 white) at 1/10/50/90/99 %: {}", list(&self.bright))];
        let t: Vec<String> = PARTS.iter().zip(&self.tint).map(|(n, c)| format!("{n} {}", lean(*c))).collect();
        out.push(format!("tint: {}; colour strength {:.0}, strongest {:.0}", t.join(", "), self.strength[0], self.strength[1]));
        let c: Vec<String> = self.colors.iter().map(|(p, c)| format!("#{:02x}{:02x}{:02x} {:.0}%", c[0], c[1], c[2], p * 100.0)).collect();
        out.push(format!("colours: {}", c.join(", ")));
        if let Some(f) = &self.focus {
            out.push(format!("sharp: {:.0}% of what has detail; fields {} (3 rows from the top; S sharp, s partly, - soft, ? no detail)", f.sharp * 100.0, map(f)));
        }
        if let Some(s) = &self.spots {
            out.push(format!("light spots: {}, {:.1}% of the width across", s.count, s.wide * 100.0));
        }
        if let Some(s) = &self.streak {
            out.push(format!("smeared {:.1}% of the width along {:.0}\u{b0} (0 level, 90 upright)", s.long * 100.0, s.angle));
        }
        if self.whole {
            out.push(format!("mean of {} pictures over the film; at=<second> also measures focus, light spots and blur", self.takes));
        }
        out.join("\n")
    }
}

/// What `mine` does otherwise than `real`, and for each what moves it. Empty: nothing that shows.
/// `stops`: how many stops of light the middle is under that of the real picture, if known.
pub fn against(real: &Look, mine: &Look, stops: Option<f32>, fstop: Option<f32>) -> Vec<String> {
    let mut out = vec![];
    let (r, m) = (&real.bright, &mine.bright);
    let mid = r[2] - m[2];
    if mid.abs() > 3.0 {
        let by = stops.map_or(String::new(), |s| format!(" by about {s:+.1}"));
        out.push(format!("middle brightness {:.0}, real {:.0}: `render exposure=`{by}, or the main light", m[2], r[2]));
    }
    // against the middle: what exposure does not move
    let dark = (r[1] - r[2]) - (m[1] - m[2]);
    if dark.abs() > 5.0 {
        let what = if dark > 0.0 { "shadows too deep: weaker sun or more sky light, haze (`world fog=`)" } else { "shadows too pale: less sky or fill light, less haze" };
        out.push(format!("dark parts {:.0} under the middle, real {:.0}: {what}", m[2] - m[1], r[2] - r[1]));
    }
    let light = (r[3] - r[2]) - (m[3] - m[2]);
    if light.abs() > 5.0 {
        let what = if light > 0.0 { "lights too weak: stronger or harder key light" } else { "lights too strong: softer or weaker key light" };
        out.push(format!("light parts {:.0} over the middle, real {:.0}: {what}", m[3] - m[2], r[3] - r[2]));
    }
    let moves = ["the sky's or the fill's colour", "material colours, or the grade", "the sun's or the key's colour (`temp=`, `color=`)"];
    for i in [2, 0, 1] {
        let (a, b) = (real.tint[i], mine.tint[i]);
        if (a[1] - b[1]).hypot(a[2] - b[2]) > 5.0 {
            out.push(format!("{} parts {}, real {}: {}", PARTS[i], lean(b), lean(a), moves[i]));
        }
    }
    let (a, b) = (real.strength[0], mine.strength[0]);
    if (a - b).abs() > 2.5 && (a / b.max(0.1) - 1.0).abs() > 0.15 {
        out.push(format!("colour strength {b:.0}, real {a:.0}: material colours, then `comp .. hsv sat=`"));
    }
    if let (Some(a), Some(b)) = (&real.focus, &mine.focus) {
        if (a.sharp - b.sharp).abs() > 0.15 {
            let what = if a.sharp < b.sharp { "a smaller fstop=, or a longer lens nearer by" } else { "a larger fstop=, or the focus on it" };
            out.push(format!("sharp {:.0}%, real {:.0}% (fields {}, real {}): {what}", b.sharp * 100.0, a.sharp * 100.0, map(b), map(a)));
        }
    }
    match (&real.spots, &mine.spots) {
        (Some(a), Some(b)) if (a.wide / b.wide - 1.0).abs() > 0.2 => {
            let k = b.wide / a.wide;
            let to = fstop.map_or(format!("fstop= times {k:.2}"), |f| format!("fstop={:.1} instead of {f:.1}", f * k));
            out.push(format!("light spots {:.1}% of the width, real {:.1}%: {to}", b.wide * 100.0, a.wide * 100.0));
        }
        (Some(a), None) => out.push(format!("no light spots, real {} of {:.1}%: small bright lamps or gaps far behind the focus, a small fstop=", a.count, a.wide * 100.0)),
        _ => {}
    }
    match (&real.streak, &mine.streak) {
        (Some(a), Some(b)) if (a.long / b.long - 1.0).abs() > 0.3 => {
            out.push(format!("smear {:.1}% of the width, real {:.1}%: `render shutter=` times {:.1}", b.long * 100.0, a.long * 100.0, a.long / b.long));
        }
        (Some(a), None) => out.push(format!("not smeared, real {:.1}% of the width along {:.0}\u{b0}: `render shutter=0.5` and a camera that moves that way", a.long * 100.0, a.angle)),
        (None, Some(b)) => out.push(format!("smeared {:.1}% of the width, the real one is not measurably: a smaller `render shutter=`", b.long * 100.0)),
        _ => {}
    }
    out
}

/// The f-stop that makes spots of light far behind the focus as large as these: `wide` is their share of the picture's width,
/// `lens` and `sensor` are mm, `focus` is metres.
///
/// ```
/// // 50 mm, f/2, focus at 2 m: a far lamp is a disc of 50^2 / (2 (2000 - 50)) = 0.641 mm on 36 mm
/// let n = kiln_io::seen::fstop(0.641 / 36.0, 50.0, 36.0, 2.0).unwrap();
/// assert!((n - 2.0).abs() < 0.01, "{n}");
/// assert_eq!(kiln_io::seen::fstop(0.02, 50.0, 36.0, 0.04), None);
/// ```
pub fn fstop(wide: f32, lens: f32, sensor: f32, focus: f32) -> Option<f32> {
    let gap = focus * 1000.0 - lens;
    (gap > 0.0 && wide > 0.0).then_some(lens * lens / (gap * wide * sensor)).filter(|n| (0.5..64.0).contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leaves of many sizes and brightnesses: detail everywhere, no direction.
    fn busy(w: usize, h: usize) -> Vec<f32> {
        let mut x = 7u32;
        let mut r = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as f32 / 16_777_216.0
        };
        let mut g = vec![90.0f32; w * h];
        for _ in 0..w * h / 60 {
            let (cx, cy, s, v) = (r() * w as f32, r() * h as f32, 2.0 + 9.0 * r() * r(), 30.0 + 160.0 * r());
            for y in (cy - s).max(0.0) as usize..((cy + s) as usize).min(h) {
                for x in (cx - s).max(0.0) as usize..((cx + s) as usize).min(w) {
                    if (x as f32 - cx).hypot(y as f32 - cy) < s {
                        g[y * w + x] = v;
                    }
                }
            }
        }
        g
    }

    fn grey(w: usize, h: usize, g: &[f32]) -> Shown {
        Shown { w, h, px: g.iter().map(|x| [x.round().clamp(0.0, 255.0) as u8; 3]).collect() }
    }

    /// 16 pictures, 90 x 160, of a film that shows something else each time; `f(picture, x, y)` is what stands around and on it.
    fn reel(f: impl Fn(usize, usize, usize) -> Option<[u8; 3]>) -> Vec<Shown> {
        let film = |k: usize, x: usize, y: usize| [60 + (k * 37 + x) % 160, 40 + (k * 91 + y) % 170, 50 + (k * 53 + x * y) % 150].map(|c| c as u8);
        (0..16).map(|k| Shown { w: 90, h: 160, px: (0..90 * 160).map(|i| f(k, i % 90, i / 90).unwrap_or(film(k, i % 90, i / 90))).collect() }).collect()
    }

    #[test]
    fn a_film_is_found_between_its_bars_whatever_is_written_on_them() {
        // letters: 40 of 90 pixels of a line, the same words all the time
        let words = |x: usize, y: usize| (8..80).contains(&x) && [(30, 36), (39, 45)].iter().any(|l| (l.0..l.1).contains(&y)) && (x * 7 + y) % 9 < 5;
        // a line less on each side
        let close = |win: [f64; 4], want: [f64; 4]| win.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.025);
        for bar in [[0; 3], [255; 3], [30, 60, 140]] {
            let text = if bar[0] > 128 { [0; 3] } else { [255; 3] };
            let around = |x: usize, y: usize| (!(55..105).contains(&y)).then(|| if words(x, y) { text } else { bar });
            let win = window(&reel(|_, x, y| around(x, y)));
            assert!(close(win, [0.0, 55.0 / 160.0, 1.0, 50.0 / 160.0]), "{bar:?}: {win:?}");
            // two of its pictures fill the frame, and most of it is dark
            let win = window(&reel(|k, x, y| if k > 13 { None } else { around(x, y).or((k > 4).then_some(bar)) }));
            assert!(close(win, [0.0, 55.0 / 160.0, 1.0, 50.0 / 160.0]), "{bar:?}: {win:?}");
        }
        // not in the middle, and with a little room beside it
        let win = window(&reel(|_, x, y| (!(80..140).contains(&y) || !(4..86).contains(&x)).then_some([240; 3])));
        assert!(close(win, [4.0 / 90.0, 0.5, 82.0 / 90.0, 60.0 / 160.0]), "{win:?}");
        // a tall one with bars beside it
        let win = window(&reel(|_, x, _| (!(30..60).contains(&x)).then_some([0; 3])));
        assert!(close(win, [1.0 / 3.0, 0.0, 1.0 / 3.0, 1.0]), "{win:?}");
        let s = &reel(|_, _, _| None)[0];
        let cut = s.cut([1.0 / 3.0, 0.5, 1.0 / 3.0, 0.25]);
        assert!((cut.w, cut.h) == (30, 40) && cut.px[0] == s.px[80 * 90 + 30] && cut.px[39 * 30 + 29] == s.px[119 * 90 + 59]);
    }

    #[test]
    fn what_only_looks_like_bars_stays() {
        let sky = [210, 214, 220];
        // the sea under a flat sky, a telephone in front of white, a round thing as wide as the frame, stars, words alone
        assert_eq!(window(&reel(|_, _, y| (y < 70).then_some(sky))), WHOLE);
        assert_eq!(window(&reel(|_, x, y| (!(20..140).contains(&y) || !(25..65).contains(&x)).then_some([255; 3]))), WHOLE);
        assert_eq!(window(&reel(|_, x, y| ((x as f64 - 45.0).hypot(y as f64 - 80.0) > 45.0).then_some([0; 3]))), WHOLE);
        assert_eq!(window(&reel(|_, x, y| Some(if (x * 31 + y * 17) % 97 == 0 { [220; 3] } else { [4; 3] }))), WHOLE);
        assert_eq!(window(&reel(|_, x, y| (!(70..76).contains(&y) || x % 2 == 0).then_some([0; 3]))), WHOLE);
        // one picture alone: two black bars of one height, and nothing less
        let one = |f: &dyn Fn(usize, usize) -> Option<[u8; 3]>| window(&reel(|_, x, y| f(x, y))[..1]);
        assert_eq!(one(&|_, y| (!(40..120).contains(&y)).then_some([2; 3])), [0.0, 0.25, 1.0, 0.5]);
        assert_eq!(one(&|x, y| (!(40..120).contains(&y)).then_some(if (x, y) == (3, 9) { [200; 3] } else { [2; 3] })), WHOLE);
    }

    #[test]
    fn colours_come_back_with_their_share() {
        let px = (0..640 * 360).map(|i| if i % 640 < 160 { [200, 60, 40] } else if i / 640 < 180 { [40, 90, 200] } else { [30, 30, 30] }).collect();
        let l = Look::of(&[Shown { w: 640, h: 360, px }], false);
        let c: Vec<_> = l.colors.iter().map(|c| (c.1, (c.0 * 100.0).round())).collect();
        assert_eq!(c.len(), 3, "{c:?}");
        for want in [([200, 60, 40], 25.0), ([40, 90, 200], 37.5f32), ([30, 30, 30], 37.5)] {
            assert!(c.iter().any(|x| x.0 == want.0 && (x.1 - want.1).abs() <= 1.0), "{c:?}");
        }
        // clean edges between even areas are sharp ones, and in the even areas there is nothing to tell by
        let f = l.focus.as_ref().unwrap();
        assert!(f.sharp > 0.7 && f.fields.iter().any(|x| x.is_none()), "{f:?}");
        assert!(l.text().contains("dark neutral"), "{}", l.text());
        assert!(against(&l, &l, None, None).is_empty());
    }

    #[test]
    fn the_sharp_half_is_found() {
        let (w, h) = (960, 540);
        let g = busy(w, h);
        let blur = soft(&g, w, h, 4.0);
        let half: Vec<f32> = (0..w * h).map(|i| if i % w < w / 2 { g[i] } else { blur[i] }).collect();
        let f = focus(&grey(w, h, &half)).unwrap();
        // thick leaves count as a little soft
        assert!((0.35..0.55).contains(&f.sharp), "{f:?}");
        assert_eq!(map(&f), "SS--/SS--/SS--");
    }

    #[test]
    fn softness_is_that_of_the_blur_for_grain_and_for_edges() {
        let (w, h) = (640, 360);
        // leaves, and one clean edge
        for g in [busy(w, h), (0..w * h).map(|i| if i % w < 320 { 60.0 } else { 160.0 }).collect()] {
            for blur in [0.0f32, 1.0, 2.0, 3.5] {
                let v = if blur > 0.0 { soft(&g, w, h, blur) } else { g.clone() };
                let (cw, s) = softness(&grey(w, h, &v));
                let mut all: Vec<f32> = s.iter().enumerate().filter(|(i, _)| (6..cw - 6).contains(&(i % cw))).filter_map(|x| *x.1).collect();
                all.sort_by(f32::total_cmp);
                let mid = rank(&all, 0.5);
                assert!(mid > blur - 0.3 && mid < 1.45 * blur + 1.3, "{blur}: {mid}");
            }
        }
    }

    #[test]
    fn a_smeared_half_is_not_sharp() {
        let (w, h) = (960, 540);
        let g = busy(w, h);
        let v: Vec<f32> = (0..w * h).map(|i| if i % w < 480 { g[i] } else { (0..13).map(|t| g[(i + t).min(i / w * w + w - 1)]).sum::<f32>() / 13.0 }).collect();
        assert_eq!(map(&focus(&grey(w, h, &v)).unwrap()), "SS--/SS--/SS--");
    }

    #[test]
    fn spots_have_their_size_and_leaves_are_none() {
        let (w, h) = (960, 540);
        let mut g = vec![30.0f32; w * h];
        for (n, (x, y)) in [(120, 90), (300, 200), (480, 80), (700, 300), (820, 420), (200, 430)].into_iter().enumerate() {
            let r = 11.0 + (n % 2) as f32;
            for (_, v) in g.iter_mut().enumerate().filter(|(i, _)| ((i % w) as f32 - x as f32).hypot((i / w) as f32 - y as f32) <= r) {
                *v = 220.0;
            }
        }
        let s = spots(&grey(w, h, &g)).unwrap();
        assert_eq!(s.count, 6);
        assert!((s.wide * w as f32 - 23.0).abs() < 1.5, "{s:?}");
        assert_eq!(spots(&grey(w, h, &vec![200.0; w * h])), None);
    }

    #[test]
    fn a_smear_has_its_length_and_its_direction() {
        let (w, h) = (960, 540);
        let g = busy(w, h);
        assert_eq!(streak(&grey(w, h, &g)), None, "sharp");
        assert_eq!(streak(&grey(w, h, &soft(&g, w, h, 5.0))), None, "out of focus");
        for (deg, long) in [(0.0f32, 21usize), (30.0, 33), (90.0, 15)] {
            let (dx, dy) = (deg.to_radians().cos(), -deg.to_radians().sin());
            let v: Vec<f32> = (0..w * h)
                .map(|i| {
                    let sum: f32 = (0..long)
                        .map(|t| {
                            let t = t as f32 - long as f32 / 2.0;
                            let (x, y) = (((i % w) as f32 + t * dx).round().clamp(0.0, w as f32 - 1.0), ((i / w) as f32 + t * dy).round().clamp(0.0, h as f32 - 1.0));
                            g[y as usize * w + x as usize]
                        })
                        .sum();
                    sum / long as f32
                })
                .collect();
            let s = streak(&grey(w, h, &v)).unwrap_or_else(|| panic!("nothing at {deg}"));
            let off = (s.angle - deg + 90.0).rem_euclid(180.0) - 90.0;
            assert!(off.abs() <= 6.0 && (s.long * w as f32 - long as f32).abs() <= 3.0, "{deg} {long}: {s:?}");
        }
    }

    #[test]
    fn a_darker_flatter_render_is_told_what_moves_it() {
        let (w, h) = (640, 360);
        let g = busy(w, h);
        let of = |f: &dyn Fn(f32) -> [f32; 3]| Look::of(&[Shown { w, h, px: g.iter().map(|x| f(*x).map(|x| x.clamp(0.0, 255.0) as u8)).collect() }], false);
        let real = of(&|x| [1.1 * x, x, 0.8 * x]);
        let mine = of(&|x| [0.6 * x, 0.6 * x, 0.6 * x]);
        let t = against(&real, &mine, Some(1.2), None).join("\n");
        assert!(t.contains("render exposure=` by about +1.2") && t.contains("light parts neutral, real orange") || t.contains("real yellow"), "{t}");
        assert!(t.contains("colour strength 0"), "{t}");
    }
}
