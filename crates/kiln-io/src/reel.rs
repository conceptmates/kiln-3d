// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `kiln look film.mp4`: a film on one page, a line for every shot, as the first thing to read before it is made again.
//!
//! Shots are told by the look before and after: a cut, a dark moment, or a turn or fade that ends in another picture. A blink is
//! none, the look comes back. A long shot in one look is parted where it changes most, so that no line stands for too much.
use crate::pano::unsaid;
use crate::seen::{lean, load, map, At, Focus, Look, Shown, Streak};
use rayon::prelude::*;
use std::path::Path;
use std::process::Command;

/// Small pictures of the film: how wide and high, how many a second, and how many at most.
const W: usize = 96;
const H: usize = 54;
const RATE: f64 = 12.0;
const MOST: f64 = 7200.0;

/// How a part begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum From {
    Start,
    Cut,
    Dark,
    /// Another look within a moment: a quick turn, or a fade.
    Turn,
    /// The same shot goes on.
    On,
}

#[derive(Clone, Debug)]
pub struct Part {
    /// Seconds.
    pub from: f64,
    pub to: f64,
    pub begins: From,
    pub look: Look,
    pub focus: Option<Focus>,
    pub streak: Option<Streak>,
    /// How much of the picture changes in a twelfth of a second, 0..1.
    pub change: f32,
    pub goes: &'static str,
}

#[derive(Clone, Debug)]
pub struct Reel {
    pub size: [usize; 2],
    pub long: f64,
    pub parts: Vec<Part>,
    /// Dark moments and blinks, seconds.
    pub dark: Vec<f64>,
}

/// What is told by the small pictures alone.
struct Small {
    px: Vec<Shown>,
    light: Vec<f32>,
    /// Nothing is drawn in it, not even white letters on black.
    black: Vec<bool>,
    /// Square roots of how often each of 216 colours is there.
    often: Vec<Vec<f32>>,
    /// Change from the picture before.
    change: Vec<f32>,
}

fn mid(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

impl Small {
    fn of(px: Vec<Shown>) -> Small {
        let light: Vec<f32> = px.par_iter().map(|s| s.px.iter().map(|c| c.iter().map(|x| f32::from(*x)).sum::<f32>()).sum::<f32>() / (3 * s.px.len()) as f32).collect();
        let often = px
            .par_iter()
            .map(|s| {
                let mut h = vec![0.0f32; 216];
                s.px.iter().for_each(|c| h[c.iter().fold(0, |a, x| a * 6 + usize::from(*x) * 6 / 256)] += 1.0);
                h.iter().map(|x| (x / s.px.len() as f32).sqrt()).collect()
            })
            .collect();
        let step = |i: usize| {
            let d: f32 = px[i].px.iter().zip(&px[i - 1].px).map(|(a, b)| (0..3).map(|k| f32::from(a[k].abs_diff(b[k]))).sum::<f32>()).sum();
            d / (3 * px[i].px.len()) as f32 / (0.5 * (light[i] + light[i - 1]) + 8.0)
        };
        let change = (0..px.len()).into_par_iter().map(|i| if i == 0 { 0.0 } else { step(i) }).collect();
        let black = px.par_iter().map(|s| s.px.iter().filter(|c| c.iter().any(|x| *x > 40)).count() * 200 < s.px.len()).collect();
        Small { light, black, often, change, px }
    }

    /// Black, or a lid that closes for a moment.
    fn dark(&self) -> Vec<bool> {
        let n = self.light.len();
        (0..n)
            .map(|i| {
                // a lid is a short dip
                self.black[i] || self.light[i] < 0.35 * mid(self.light[i.saturating_sub(7)..(i + 8).min(n)].to_vec())
            })
            .collect()
    }

    /// How far the look of the three quarters of a second before `i` is from that after it, 0..1.
    fn turns(&self, dark: &[bool], rate: f64) -> Vec<f32> {
        let (n, far) = (self.light.len(), (rate * 0.75).round().max(3.0) as usize);
        let mean = |r: std::ops::Range<usize>| -> Option<Vec<f32>> {
            let on: Vec<usize> = r.filter(|i| !dark[*i]).collect();
            (on.len() > 2).then(|| (0..216).map(|k| (on.iter().map(|i| self.often[*i][k].powi(2)).sum::<f32>() / on.len() as f32).sqrt()).collect())
        };
        (0..n)
            .into_par_iter()
            .map(|i| match (mean(i.saturating_sub(far)..i.saturating_sub(1)), mean((i + 1).min(n)..(i + far).min(n))) {
                (Some(a), Some(b)) => 1.0 - a.iter().zip(&b).map(|(a, b)| a * b).sum::<f32>(),
                _ => 0.0,
            })
            .collect()
    }
}

/// Where the parts begin, as picture numbers, and which moments are dark.
fn parted(s: &Small, rate: f64) -> (Vec<(usize, From)>, Vec<usize>) {
    let n = s.light.len();
    let dark = s.dark();
    let turns = s.turns(&dark, rate);
    let sec = |x: f64| (x * rate).round() as usize;
    // the largest of its neighbourhood
    let peak = |i: usize, r: usize| turns[i.saturating_sub(r)..(i + r + 1).min(n)].iter().all(|x| *x <= turns[i]) && (i == 0 || turns[i - 1] < turns[i]);
    let jump = |i: usize| {
        let near: Vec<f32> = (i.saturating_sub(6).max(1)..(i + 7).min(n)).filter(|j| *j != i).map(|j| s.change[j]).collect();
        i > 0 && s.change[i] > 2.2 * mid(near) + 0.12
    };
    let mut at: Vec<(usize, From)> = vec![];
    for (i, turn) in turns.iter().enumerate().take(n).skip(1) {
        if *turn <= 0.12 || !peak(i, sec(0.7)) {
            continue;
        }
        let near = i.saturating_sub(2)..(i + 4).min(n);
        let begins = if let Some(j) = near.clone().rev().find(|j| dark[*j]) {
            ((j..n).find(|k| !dark[*k]).unwrap_or(j), From::Dark)
        } else if let Some(j) = near.filter(|j| jump(*j)).max_by(|a, b| s.change[*a].total_cmp(&s.change[*b])) {
            (j, From::Cut)
        } else {
            (i, From::Turn)
        };
        at.push(begins);
    }
    // black that lasts is an end, whatever comes after it
    let mut moments = vec![];
    let mut i = 0;
    while i < n {
        let end = (i..n).find(|j| !dark[*j]).unwrap_or(n);
        if end > i {
            if i > 0 && end < n {
                moments.push((i + end) / 2);
            }
            if (end - i) as f64 > 0.5 * rate && end < n && !at.iter().any(|a| a.0.abs_diff(end) <= sec(0.7)) {
                at.push((end, From::Dark));
            }
        }
        i = end + 1;
    }
    let first = dark.iter().position(|d| !d).unwrap_or(0);
    at.retain(|a| a.0 > first + sec(0.3) && a.0 + sec(0.3) < n);
    at.push((first, From::Start));
    at.sort_by_key(|a| a.0);
    // long ones, at the largest change that is left in them
    loop {
        let ends: Vec<usize> = at.iter().skip(1).map(|a| a.0).chain([n]).collect();
        let more = at.iter().zip(&ends).find_map(|(a, end)| {
            let inner = a.0 + sec(1.0)..end.saturating_sub(sec(1.0));
            (end - a.0 > sec(3.5)).then(|| inner.filter(|i| turns[*i] > 0.045 && peak(*i, sec(0.5))).max_by(|x, y| turns[*x].total_cmp(&turns[*y])))?
        });
        let Some(i) = more else { break };
        at.push((i, From::On));
        at.sort_by_key(|a| a.0);
    }
    (at, moments)
}

/// Size and rate a second of the small pictures [`shots`] wants.
pub const SMALL: ([usize; 2], f64) = ([W, H], RATE);

/// Where shots begin in small pictures of a film, and where a long one is parted: the number of the first picture, and how.
pub fn shots(px: Vec<Shown>, rate: f64) -> Vec<(usize, From)> {
    // under half a second there is one
    if px.len() < 6 { vec![(0, From::Start)] } else { parted(&Small::of(px), rate).0 }
}

/// The way of the camera in a part, when most of it goes one way: how the four quarters of the picture move.
fn goes(px: &[&Shown]) -> &'static str {
    const FAR: isize = 9;
    let grey: Vec<Vec<i32>> = px.iter().map(|s| s.px.iter().map(|c| c.iter().map(|x| i32::from(*x)).sum()).collect()).collect();
    let step = |a: &[i32], b: &[i32], (x0, y0): (usize, usize)| -> Option<[f32; 2]> {
        let off = |dx: isize, dy: isize| -> i32 {
            let mut sum = 0;
            for y in (y0 + 9..y0 + H / 2 - 9).step_by(2) {
                for x in (x0 + 9..x0 + W / 2 - 9).step_by(2) {
                    sum += (a[y * W + x] - b[(y as isize + dy) as usize * W + (x as isize + dx) as usize]).abs();
                }
            }
            sum
        };
        let still = off(0, 0);
        let (best, x, y) = (-FAR..=FAR).flat_map(|y| (-FAR..=FAR).map(move |x| (x, y))).map(|(x, y)| (off(x, y), x, y)).min()?;
        // a match has to be one
        (best * 10 < still * 8 || still < 400).then_some(if still < 400 {
            [0.0; 2]
        } else {
            [x as f32, y as f32]
        })
    };
    let all: Vec<[f32; 3]> = (1..px.len())
        .into_par_iter()
        .filter_map(|i| {
            let q: Vec<[f32; 2]> = [(0, 0), (W / 2, 0), (0, H / 2), (W / 2, H / 2)].into_iter().filter_map(|c| step(&grey[i - 1], &grey[i], c)).collect();
            let [a, b, c, d] = q.as_slice() else { return None };
            let mean = |k: usize| (a[k] + b[k] + c[k] + d[k]) / 4.0;
            Some([mean(0), mean(1), (b[0] + d[0] - a[0] - c[0] + c[1] + d[1] - a[1] - b[1]) / 8.0])
        })
        .collect();
    if all.len() < 4 || all.len() * 3 < px.len() {
        return "";
    }
    let sum = |k: usize| all.iter().map(|v| v[k]).sum::<f32>() / all.len() as f32;
    let agree = |k: usize| all.iter().filter(|v| v[k] * sum(k) > 0.0).count() * 10 >= all.len() * 6;
    let k = (0..3).max_by(|a, b| sum(*a).abs().total_cmp(&sum(*b).abs())).unwrap_or(0);
    if sum(k).abs() < 0.4 || !agree(k) {
        return "";
    }
    // the picture goes the other way than the camera
    match (k, sum(k) > 0.0) {
        (0, true) => "to the left",
        (0, false) => "to the right",
        (1, true) => "up",
        (1, false) => "down",
        (_, true) => "forward",
        (_, false) => "back",
    }
}

fn read(path: &Path) -> Result<(Vec<Shown>, f64, f64, [usize; 2]), String> {
    let name = path.display();
    if !path.exists() {
        return Err(format!("{name}: there is no such file"));
    }
    let run = |c: &mut Command| c.output().map_err(|e| format!("ffmpeg reads a film, and it does not start: {e}"));
    let o = run(Command::new("ffprobe").args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height:format=duration", "-of", "default=nw=1:nk=1"]).arg(path))?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    let v: Vec<f64> = t.lines().filter_map(|l| l.trim().parse().ok()).collect();
    let [w, h, long] = v[..] else { return Err(format!("{name}: no film with a length")) };
    let rate = RATE.min(MOST / long.max(0.1));
    let from = unsaid(path).map_or(String::new(), |m| format!(":in_color_matrix={m}"));
    let size = format!("fps={rate:.6},scale={W}:{H}:flags=area{from}:out_range=full,format=rgb24");
    let o = run(Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-an", "-vf", &size, "-f", "rawvideo", "-"]))?;
    let px: Vec<Shown> = o
        .stdout
        .as_chunks::<3>()
        .0
        .as_chunks::<{ W * H }>()
        .0
        .iter()
        .map(|c| Shown {
            w: W,
            h: H,
            px: c.to_vec(),
        })
        .collect();
    if px.len() < 6 {
        return Err(format!("{name}: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("too short for a film")));
    }
    Ok((px, rate, long, [w as usize, h as usize]))
}

impl Reel {
    pub fn of(path: &Path) -> Result<Reel, String> {
        let (px, rate, long, size) = read(path)?;
        let s = Small::of(px);
        let (at, moments) = parted(&s, rate);
        let dark = s.dark();
        let n = s.px.len();
        let ends: Vec<usize> = at.iter().skip(1).map(|a| a.0).chain([n]).collect();
        let parts = at
            .par_iter()
            .zip(&ends)
            .map(|((a, begins), b)| {
                let on: Vec<usize> = (*a..*b).filter(|i| !dark[*i]).collect();
                let of: Vec<&Shown> = on.iter().map(|i| &s.px[*i]).collect();
                let own: Vec<Shown> = of.iter().step_by((of.len() / 24).max(1)).map(|s| (*s).clone()).collect();
                let moves = |i: &usize| s.change[(*i).max(1)].max(s.change[(i + 1).min(n - 1)]);
                // sharpness where it stands stillest, smear where it moves most
                let inner = &on[(on.len() / 8).min(on.len().saturating_sub(1))..on.len() - on.len() / 8];
                let one = |i: Option<&usize>| i.and_then(|i| load(path, At(Some((*i as f64 / rate, *i as f64 / rate)))).ok()).map(|v| Look::of(&v, false));
                let calm = one(inner.iter().min_by(|a, b| moves(a).total_cmp(&moves(b))));
                let quick = one(inner.iter().max_by(|a, b| moves(a).total_cmp(&moves(b))));
                Part {
                    from: *a as f64 / rate,
                    to: (*b as f64 / rate).min(long),
                    begins: *begins,
                    look: Look::of(&own, true),
                    focus: calm.and_then(|l| l.focus),
                    streak: quick.and_then(|l| l.streak),
                    change: mid(on.iter().skip(1).map(|i| s.change[*i]).collect()),
                    goes: goes(&of),
                }
            })
            .collect();
        Ok(Reel { size, long, parts, dark: moments.into_iter().map(|i| i as f64 / rate).collect() })
    }

    /// With this many colours a line, and at most `rows` lines.
    pub fn text(&self, name: &str, colors: usize, rows: usize) -> String {
        let count = |f: From| self.parts.iter().filter(|p| p.begins == f).count();
        let mut head = format!("{name} {}x{}, {:.1} s", self.size[0], self.size[1], self.long);
        for (f, what) in [(From::Cut, "cuts"), (From::Turn, "quick turns or fades"), (From::Dark, "through black")] {
            match count(f) {
                0 => {}
                1 => head += &format!(", 1 {}", what.replace("cuts", "cut").replace("turns or fades", "turn or fade")),
                n => head += &format!(", {n} {what}"),
            }
        }
        if !self.dark.is_empty() {
            let t: Vec<String> = self.dark.iter().take(8).map(|t| format!("{t:.1}")).collect();
            head += &format!("; dark moments at {} s", t.join(" "));
        }
        let mut out = vec![
            head,
            "seconds, how it begins | light at 10/50/90 % (0..100) | tint dark, middle, light; colour strength | main colours | sharp fields, 3 rows from the top (S sharp, s partly, - soft, ? no detail) | movement".into(),
        ];
        for p in self.parts.iter().take(rows) {
            let begins = match p.begins {
                From::Start => "",
                From::Cut => " cut",
                From::Dark => " from black",
                From::Turn => " turn",
                From::On => " goes on",
            };
            let l = &p.look;
            let c: Vec<String> = l.colors.iter().take(colors).map(|(n, c)| format!("#{:02x}{:02x}{:02x} {:.0}%", c[0], c[1], c[2], n * 100.0)).collect();
            let moves = match p.change {
                x if x < 0.015 => "still",
                x if x < 0.1 => "slow",
                x if x < 0.28 => "moving",
                _ => "fast",
            };
            let mut line = format!(
                "{:.1}-{:.1}{begins} | {:.0}/{:.0}/{:.0} | {}; {:.0} | {} | {} | {moves}",
                p.from, p.to, l.bright[1], l.bright[2], l.bright[3], l.tint.map(lean).join(", "), l.strength[0], c.join(" "),
                p.focus.as_ref().map_or("?".into(), map)
            );
            if !p.goes.is_empty() {
                line += &format!(" {}", p.goes);
            }
            if let Some(s) = &p.streak {
                line += &format!(", smeared {:.1}% of the width", s.long * 100.0);
            }
            out.push(line);
        }
        if self.parts.len() > rows {
            out.push(format!("{} more parts from {:.1} s on", self.parts.len() - rows, self.parts[rows].from));
        }
        out.push("closer: at=<second> or at=a..b; against a render: vs=. How far the sharp things are a picture does not say: depth=".into());
        out.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of film is twelve of these: stripes of a colour that slide `go` pixels a picture.
    fn shot(c: [u8; 3], n: usize, go: usize) -> Vec<Shown> {
        (0..n)
            .map(|t| {
                let px = (0..W * H).map(|i| {
                    let (x, y) = (i % W + t * go, i / W);
                    let k = 40 + (x / 5 * 31 + y / 5 * 17 + (x / 5) * (y / 5) * 7) % 60;
                    c.map(|v| (usize::from(v) * k / 100) as u8)
                });
                Shown { w: W, h: H, px: px.collect() }
            })
            .collect()
    }

    #[test]
    fn cuts_are_found_and_blinks_are_none() {
        let black = |n: usize| shot([0; 3], n, 0);
        let film = [shot([220, 160, 90], 30, 0), shot([80, 160, 230], 14, 1), black(2), shot([80, 160, 230], 14, 1), black(12), shot([90, 200, 90], 24, 0)].concat();
        let (at, dark) = parted(&Small::of(film), 12.0);
        assert_eq!(at, [(0, From::Start), (30, From::Cut), (72, From::Dark)], "{dark:?}");
        assert_eq!(dark.len(), 2);
    }

    #[test]
    fn a_long_shot_is_parted_where_it_changes() {
        let film = [shot([200, 160, 90], 48, 0), shot([200, 148, 104], 48, 0)].concat();
        let (at, _) = parted(&Small::of(film), 12.0);
        assert!(at.len() == 2 && (47..=48).contains(&at[1].0), "{at:?}");
        let same: Vec<Shown> = shot([200, 160, 90], 96, 0);
        assert_eq!(parted(&Small::of(same), 12.0).0.len(), 1);
    }

    #[test]
    fn the_way_of_the_camera() {
        let to = |go: usize| shot([200, 160, 90], 12, go);
        let of = |v: &[Shown]| goes(&v.iter().collect::<Vec<_>>());
        assert_eq!(of(&to(3)), "to the right");
        assert_eq!(of(&to(0)), "");
        let mut back = to(3);
        back.reverse();
        assert_eq!(of(&back), "to the left");
    }
}
