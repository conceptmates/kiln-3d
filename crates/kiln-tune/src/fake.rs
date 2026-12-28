//! A renderer that draws nothing: noise, softness and darkness by formula, so that the right answer is known.
use crate::bench::{Ask, Bench, Film, Got, Secs, Shot};
use crate::knobs::{poses, Facts, Set};
use crate::notebook::{Block, Notebook};
use crate::places::{unit, Rect};
use crate::search::{why_not, ByHand, From, Plan};
use crate::see::{Harm, Numbers, Sizes, View};
use crate::stretch::tests::row;
use crate::stretch::Row;
use crate::{dice, notebook};

#[derive(Clone)]
struct Fake {
    film: Film,
    rows: Vec<Row>,
    /// Noise of one sample, for each frame, L.
    noise: Vec<f64>,
    /// Fine detail lost and light lost by few samples, false pattern of too few poses.
    soft: f64,
    dark: f64,
    ghost: f64,
    black: std::ops::Range<i32>,
    /// Frames that a small look finds noisy, though nothing can be seen in them.
    dim: std::ops::Range<i32>,
    key: u64,
    sums: Vec<(i32, Set, u32)>,
    asked: Vec<String>,
    looked: Vec<i32>,
    /// Asks that end in an error, and how the seconds are off.
    fails: Vec<usize>,
    shake: f64,
    samples: f64,
}

/// So many samples leave this much of what is lost.
fn loss(n: f64) -> f64 {
    n.powf(-0.5) - 64f64.powf(-0.5)
}

impl Fake {
    fn new(ways: &[(i32, f32)], noise: &[f64]) -> Fake {
        let (mut rows, mut all, mut f) = (Vec::new(), Vec::new(), 1);
        for ((n, way), noise) in ways.iter().zip(noise) {
            rows.extend((f..f + n).map(|f| row(f, *way)));
            all.extend((0..*n).map(|_| *noise));
            f += n;
        }
        let film = Film { frames: [1, f - 1], fps: 60.0, size: [480, 270] };
        Fake {
            film, rows, noise: all, soft: 0.0, dark: 0.0, ghost: 0.0, black: 0..0, dim: 0..0, key: 1, sums: vec![], asked: vec![], looked: vec![], fails: vec![],
            shake: 1.0, samples: 0.0,
        }
    }

    fn secs(&self, set: &Set, share: f64) -> Secs {
        // 13 % up or down, by the number of the ask
        let off = 1.0 + (self.shake - 1.0) * if dice(3, self.asked.len() as u64).is_multiple_of(2) { 1.0 } else { -1.0 };
        let trace = 0.2 * f64::from(set.spp()) * share * off;
        Secs { wall: trace + 0.5 * off, trace, denoise: 0.0 }
    }

    fn poses(&self, frame: i32, set: &Set) -> u32 {
        self.rows.iter().find(|r| r.frame == frame).map_or(1, |r| poses(set.spp(), r.poses, set.get("poses")))
    }

    /// A side with `n` samples.
    fn draw(&self, frame: i32, area: &[Rect], n: f64, fewer: bool, seed: u64) -> View {
        let side = Sizes::of(480).judged;
        let amp = self.noise[(frame - 1) as usize] * n.powf(-0.235);
        let squares: Vec<Vec<f64>> = area.iter().enumerate().map(|(k, a)| {
            if self.black.contains(&frame) || self.dim.contains(&frame) {
                return vec![0.0; side * side];
            }
            let place = dice(self.key ^ u64::from(a.x) << 20 ^ u64::from(a.y), 0);
            let fine = pattern(place, side);
            let (own, tex) = (pattern(seed.wrapping_add(k as u64 * 7919), side), 2.0 + 2.0 * k as f64);
            let kept = 1.0 - self.soft * loss(n);
            (0..side * side).map(|i| {
                let far = fine[i / side * side + (i + 2) % side];
                let ghost = if fewer { self.ghost } else { 0.0 };
                50.0 - self.dark * loss(n) + tex * (kept * (1.0 - ghost) * fine[i] + ghost * far) + amp * tex.powf(0.58) * own[i]
            }).collect()
        }).collect();
        View::made(&squares, 480)
    }

    /// What a very long look would say about this setting.
    fn truth(&self, frame: i32, set: &Set) -> f64 {
        let area: Vec<Rect> = (0..4).map(|i| Rect { x: i * 96, y: 96, side: 96 }).collect();
        let fewer = self.poses(frame, set) < self.poses(frame, &Set::plain());
        const TRIES: u64 = 4;
        (0..TRIES).map(|t| {
            let side = |k: u64, n: u32, fewer| self.draw(frame, &area, f64::from(n), fewer, 1 << 40 | t << 8 | k);
            let v = [side(0, set.spp(), fewer), side(1, set.spp(), fewer), side(2, 64, false), side(3, 64, false)];
            Numbers::of(&[&v[0], &v[1]], &[&v[2], &v[3]], &[1.0; 4]).seen().seen
        }).sum::<f64>() / TRIES as f64
    }

    /// Little noise, but so dark with few samples that `spp` still pass and the next fewer do not.
    fn needing(mut self, spp: u32) -> Fake {
        let steps = [8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0];
        let i = steps.iter().position(|s| *s == f64::from(spp)).unwrap();
        // both as far from the limit of 0.5 L as they can be
        self.dark = 0.5 / (loss(steps[i]) * loss(steps[i - 1])).sqrt();
        self.noise.iter_mut().for_each(|n| *n = 0.4);
        self
    }
}

/// Noise with a deviation of 1 and a mean of 0, a little soft.
fn pattern(key: u64, side: usize) -> Vec<f64> {
    let n = side + 1;
    let raw: Vec<f64> = (0..(n * n) as u64).map(|i| {
        let d = dice(key, i);
        // the sum of four even dice is close to a normal one
        (0..4).map(|k| ((d >> (16 * k)) & 0xffff) as f64 / 65536.0 - 0.5).sum::<f64>() * 3f64.sqrt()
    }).collect();
    let soft: Vec<f64> = (0..side * side).map(|i| {
        let at = i / side * n + i % side;
        (raw[at] + raw[at + 1] + raw[at + n] + raw[at + n + 1]) / 2.0
    }).collect();
    let mean = soft.iter().sum::<f64>() / soft.len() as f64;
    soft.iter().map(|v| v - mean).collect()
}

impl Bench for Fake {
    fn film(&self) -> Film {
        self.film
    }

    fn kind(&self) -> String {
        "fake".into()
    }

    fn ask(&mut self, a: &Ask) -> Result<Got, String> {
        let share = |area: &[Rect]| if area.is_empty() { 1.0 } else { 0.284 };
        self.asked.push(format!("{a:?}").split([' ', '(']).next().unwrap_or("").to_string());
        if self.fails.contains(&self.asked.len()) {
            return Err("the card is gone".into());
        }
        Ok(match a {
            Ask::Rows => Got::Rows(self.rows.clone()),
            Ask::Scout(f) => {
                self.looked.push(*f);
                Got::Scout((!self.black.contains(f)).then(|| self.noise[(*f - 1) as usize] as f32))
            }
            Ask::Trace { frame, set, seed, area } => {
                assert!(seed >> 31 == 1 && !self.sums.iter().any(|s| s.2 == *seed && s.0 == *frame), "a seed twice, or one of the film");
                self.sums.push((*frame, *set, *seed));
                self.samples += f64::from(set.spp()) * share(area);
                Got::Sum(self.sums.len() - 1, self.secs(set, share(area)))
            }
            Ask::Film { frame, set } => {
                self.sums.push((*frame, *set, *frame as u32));
                self.samples += f64::from(set.spp());
                Got::Sum(self.sums.len() - 1, self.secs(set, 1.0))
            }
            Ask::Map { .. } => {
                let u = unit(self.film.size);
                let n = (480 / u * (270 / u)) as usize;
                Got::Map { fine: vec![1.0; n], way: vec![0.0; n] }
            }
            Ask::Forget => {
                self.sums.clear();
                Got::Done
            }
            Ask::Finish { .. } => return Err("not here".into()),
        })
    }

    fn view(&mut self, s: Shot, area: &[Rect]) -> Result<(View, Secs), String> {
        self.asked.push("view".into());
        let mut all: Vec<_> = s.add.iter().map(|i| self.sums[*i]).collect();
        if s.with_ground {
            all.push(self.sums[s.ground]);
        }
        assert!(all.iter().all(|a| a.0 == s.frame), "sums of another frame");
        let n: u32 = all.iter().map(|a| a.1.spp()).sum();
        let seed = all.iter().fold(self.key, |k, a| dice(k ^ u64::from(a.2), a.0 as u64));
        // the poses of the sum that has the most
        let most = all.iter().map(|a| self.poses(s.frame, &a.1)).max().unwrap_or(1);
        let fewer = most < self.poses(s.frame, &Set::plain());
        Ok((self.draw(s.frame, area, f64::from(n), fewer, seed), Secs { wall: 0.5, trace: 0.0, denoise: 0.3 }))
    }

    fn noise(&mut self, _: i32, _: [usize; 2]) -> Result<(Vec<f32>, Secs), String> {
        let u = unit(self.film.size);
        Ok((vec![1.0; (480 / u * (270 / u)) as usize], Secs { wall: 0.5, trace: 0.0, denoise: 0.3 }))
    }
}

const ON: Facts = Facts { spp_in_scene: false, spp_in_call: false, denoised: true, transparent: false, layers: false, audit: false };

/// Plan and check all of it, as `kiln tune` does.
fn all(f: &mut Fake, from: From) -> Plan {
    let key = f.key;
    let mut p = Plan::make(f, key, &[], &[], from).unwrap();
    for i in 0..p.parts.len() {
        p.check(f, i).1.unwrap();
    }
    p
}

fn spp(p: &Plan) -> Vec<u32> {
    p.parts.iter().map(|p| p.set.spp()).collect()
}

#[test]
fn a_film_gets_what_it_needs() {
    for n in [12, 32] {
        let mut f = Fake::new(&[(300, 40.0)], &[1.0]).needing(n);
        let p = all(&mut f, From::Nothing);
        assert_eq!(spp(&p), [n], "{:?}", p.parts);
        let not = p.parts[0].not.clone().unwrap();
        assert!(not.0 < n && not.1 > 1.0 && !p.parts[0].checks.is_empty(), "{:?}", p.parts);
    }
}

/// `films` made-up films against trying every count many times. The noise falls by only a fourteenth from 12 to 16 samples,
/// less than one reading scatters, so the answer may be one value off where two are nearly the same.
fn against_everything(first: u64, films: u64) {
    let steps = [8, 12, 16, 24, 32, 48, 64];
    let (mut over, mut dear, mut exact) = (Vec::new(), Vec::new(), 0);
    for key in first..first + films {
        let die = |n: u64| (dice(key, n) >> 11) as f64 / (1u64 << 53) as f64;
        let mut f = Fake::new(&[(300, 40.0)], &[0.8 + 4.5 * die(1)]);
        (f.key, f.soft, f.dark) = (key, 0.35 * die(2) * die(3), 2.5 * die(4) * die(5));
        let p = all(&mut f, From::Nothing);
        // what was refused is told as more than the 1.0 that is allowed
        assert!(p.parts[0].not.as_ref().is_none_or(|n| n.1 > 1.05), "{:?}", p.parts);
        let n = p.parts[0].set.spp();
        let truth = |n: u32| if n == 64 { 0.0 } else { f.truth(150, &Set::plain().with("spp", n as f32)) };
        if truth(n) > 1.15 {
            over.push((key, n, truth(n)));
        }
        let right = steps.into_iter().find(|n| truth(*n) <= 1.0).unwrap_or(64);
        exact += usize::from(right == n);
        // the next cheaper would clearly have done; in pictures as small as these one reading scatters by 0.15
        if let Some(below) = steps.iter().rev().find(|s| **s < n).filter(|s| truth(**s) < 0.8) {
            dear.push((key, n, right, truth(*below)));
        }
    }
    println!("{films} films: {exact} got the lowest count that passes, over: {over:?}, needlessly dear: {dear:.2?}");
    assert!(100 * over.len() as u64 <= films && 10 * dear.len() as u64 <= films);
}

#[test]
fn made_up_films_1() {
    against_everything(0, 40);
}

#[test]
fn made_up_films_2() {
    against_everything(1000, 40);
}

#[test]
fn seconds_choose_nothing() {
    let film = || {
        let mut f = Fake::new(&[(300, 40.0), (400, 6.0), (300, 40.0)], &[2.0, 1.2, 3.0]);
        f.soft = 0.1;
        f
    };
    let (mut a, mut b) = (film(), film());
    b.shake = 1.13;
    let (p, q) = (all(&mut a, From::Nothing), all(&mut b, From::Nothing));
    assert_eq!((spp(&p), p.runs(), &a.asked), (spp(&q), q.runs(), &b.asked));
    assert!(!p.early && p.parts.len() == 3 && spp(&p)[2] >= spp(&p)[0], "{:?}", spp(&p));
}

#[test]
fn the_lowest_count_is_not_tested_anew() {
    let mut f = Fake::new(&[(300, 40.0)], &[0.4]);
    let b = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap().block("m");
    let mut p = Plan::make(&mut f, 2, &[], &[], From::Old(&b)).unwrap();
    f.asked.clear();
    p.check(&mut f, 0).1.unwrap();
    // two checks, as it has fewer poses than plain: the quick picture, the other side and two of plain
    assert_eq!((spp(&p), f.asked.iter().filter(|a| *a == "Trace").count()), (vec![8], 2 * 4));
}

#[test]
fn tests_stay_under_their_bound() {
    for (n, groups, checks) in [(300, 1.0, 2.0), (900, 2.0, 5.0), (1740, 3.0, 9.0)] {
        let ways: Vec<(i32, f32)> = (0..n / 300).map(|i| (300, if i % 2 == 0 { 40.0 } else { 6.0 })).collect();
        let noise: Vec<f64> = (0..ways.len()).map(|i| 1.0 + 0.9 * i as f64).collect();
        let mut f = Fake::new(&ways, &noise);
        let p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
        // in plain frames
        let tests = f.samples / 64.0;
        assert!(tests <= 1.5 * groups, "{n} frames: {tests} for the tests");
        let mut q = p.clone();
        f.samples = 0.0;
        let found: usize = (0..q.parts.len()).map(|i| q.check(&mut f, i).0.len()).sum();
        let fails: usize = q.parts.iter().map(|p| p.checks.iter().filter(|c| c.seen > 1.0).count()).sum();
        // the film's frame, its second side and two of plain in the pieces; a third side of each when it is near
        let most: f64 = q.parts.iter().flat_map(|p| p.checks.iter().map(|_| 0.9 + 1.6 * f64::from(p.set.spp()) / 64.0)).sum();
        assert!(found as f64 <= checks + 2.0 * fails as f64 && f.samples / 64.0 <= most, "{found} checks took {}, not {most}", f.samples / 64.0);
    }
}

#[test]
fn one_error_changes_nothing_and_two_end_it() {
    let mut f = Fake::new(&[(300, 40.0)], &[2.0]);
    let want = spp(&all(&mut f, From::Nothing));
    let first = f.asked.iter().position(|a| a == "Trace").unwrap() + 1;
    let last = f.asked.iter().rposition(|a| a == "Trace").unwrap();
    for at in [first, first + 1, first + 4, last] {
        let mut g = Fake::new(&[(300, 40.0)], &[2.0]);
        g.fails = vec![at];
        assert_eq!(spp(&all(&mut g, From::Nothing)), want, "error at {at}");
    }
    let mut g = Fake::new(&[(300, 40.0)], &[2.0]);
    g.fails = vec![first, first + 2];
    assert_eq!(Plan::make(&mut g, 1, &[], &[], From::Nothing).unwrap_err(), "the card is gone");
}

/// The card is gone at the second check: what the first one found still counts.
#[test]
fn what_a_check_found_outlives_an_error() {
    let mut f = Fake::new(&[(120, 40.0)], &[1.0]).needing(32);
    let mut p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
    let mut g = f.clone();
    p.clone().check(&mut g, 0).1.unwrap();
    let films: Vec<usize> = (1..).zip(&g.asked).filter(|a| a.1 == "Film").map(|a| a.0).collect();
    f.fails = (films[1]..films[1] + 99).collect();
    let (found, end) = p.check(&mut f, 0);
    assert!(end.is_err() && found.len() == 1 && found[0].seen > 1.0, "{found:?}");
    assert_eq!((spp(&p), found[0].was.spp(), found[0].now.spp(), p.guessed), (vec![32], 24, 32, false));
}

#[test]
fn black_frames_are_neither_tested_nor_checked() {
    let mut f = Fake::new(&[(400, 40.0)], &[2.0]);
    f.black = 60..130;
    let p = all(&mut f, From::Nothing);
    let c = &p.parts[0];
    assert!(!c.checks.is_empty() && c.checks.iter().all(|c| !f.black.contains(&c.frame)) && !f.black.contains(&c.seen.as_ref().unwrap().frame));
    assert!(p.parts[0].set.spp() < 64);
    // all of it black: nothing is known, so plain
    f.black = 0..1000;
    assert_eq!(spp(&all(&mut f, From::Nothing)), [64]);
}

#[test]
fn a_scene_that_was_cured_is_tested_anew() {
    let mut f = Fake::new(&[(300, 40.0)], &[0.4]);
    f.dark = 36.0;
    let b = all(&mut f, From::Nothing).block("m");
    assert_eq!(b.lines[0].set, Set::plain());
    f.dark = 0.0;
    assert!(spp(&all(&mut f, From::Old(&b)))[0] < 64);
}

#[test]
fn what_is_drawn_plain_is_not_checked() {
    // the camera stands, so B is drawn with the samples of A
    let mut f = Fake::new(&[(400, 40.0), (400, 6.0)], &[1.0; 2]);
    f.rows.iter_mut().for_each(|r| r.camera_moves = false);
    let mut p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
    p.parts[0].set = Set::plain();
    assert!(p.parts[1].set.spp() < 64 && p.due(1));
    f.asked.clear();
    assert!(p.check(&mut f, 1).0.is_empty() && f.asked.is_empty() && !p.due(1), "{:?}", f.asked);
}

#[test]
fn too_few_poses_are_found_and_cured() {
    // 12 samples have 48 poses where plain has 64; the test sees it, or the check does
    let mut f = Fake::new(&[(300, 160.0)], &[1.0]).needing(12);
    let calm = all(&mut f.clone(), From::Nothing);
    assert_eq!(spp(&calm), [12]);
    f.ghost = 0.3;
    let p = all(&mut f, From::Nothing);
    let s = p.parts[0].set;
    assert!(poses(s.spp(), 64, s.get("poses")) >= 64, "{:?}", p.parts);
    // a check that sees steps asks for more poses, not for more samples
    let mut old = calm.block("m");
    old.key = 5;
    let mut q = Plan::make(&mut f, 6, &[], &[], From::Old(&old)).unwrap();
    let found = q.check(&mut f, 0).0;
    assert!(found[0].by == Harm::Steps && found[0].now == Set::plain().with("spp", 12.0).with("poses", 1.5), "{found:?}");
    assert!(found[1].frame == found[0].frame && found[1].seen <= 1.0, "{found:?}");
}

#[test]
fn a_known_film_keeps_what_it_was_drawn_with() {
    let mut f = Fake::new(&[(400, 40.0), (400, 6.0)], &[1.0; 2]);
    let spp = |n: f32| Set::plain().with("spp", n);
    let film = |f: &mut Fake, a: f32, b: f32| {
        let mut p = Plan::make(f, 1, &[], &[], From::Nothing).unwrap();
        p.parts.iter_mut().zip([a, b]).for_each(|(p, n)| (p.set, p.light) = (spp(n), 0.0));
        p
    };
    // the second between 64 and 16 is no stretch of its own
    let p = film(&mut f, 64.0, 16.0);
    let b = p.block("m");
    assert_eq!(b.lines.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["A", "B2", "B"]);
    let q = Plan::make(&mut f, 1, &[], &[], From::Same(&b)).unwrap();
    assert_eq!((q.parts.len(), q.runs(), q.block("m").lines.len()), (2, p.runs(), 3));
    // the camera stands: B was raised when A was drawn, later nobody would choose that step
    f.rows.iter_mut().for_each(|r| r.camera_moves = false);
    let mut p = film(&mut f, 24.0, 24.0);
    p.drawn_to(401);
    p.parts[1].set = spp(32.0);
    let made = p.runs();
    assert_eq!(made.iter().map(|r| (r.frames, r.set.spp())).collect::<Vec<_>>(), [([1, 400], 24), ([401, 800], 32)]);
    p.drawn_to(700);
    assert_eq!(p.runs(), made);
    let q = Plan::make(&mut f, 1, &[], &[], From::Same(&p.block("m"))).unwrap();
    assert_eq!(q.runs(), made);
}

/// However much of a stretch is drawn, its last second is what was planned.
#[test]
fn what_is_under_way_goes_on() {
    let mut f = Fake::new(&[(600, 40.0), (600, 6.0)], &[1.0; 2]);
    let mut p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
    let spp = |n: f32| Set::plain().with("spp", n);
    p.parts.iter_mut().zip([12.0, 48.0]).for_each(|(p, n)| (p.set, p.light) = (spp(n), 0.0));
    let told = |p: &Plan| p.runs().iter().map(|r| (r.frames[0], r.set.spp())).collect::<Vec<_>>();
    let made = told(&p);
    assert_eq!(made, [(1, 12), (541, 24), (601, 48)]);
    for frame in [300, 541, 571, 600, 601, 700] {
        let mut q = p.clone();
        q.drawn_to(frame);
        assert_eq!(told(&q), made, "drawn to {frame}");
        (p, _) = (q, ());
        if frame == 571 {
            // B turns out to need more: what is left of A goes there without a step back
            let mut q = p.clone();
            q.parts[1].set = spp(64.0);
            assert_eq!(told(&q), [(1, 12), (541, 24), (571, 32), (601, 64)]);
        }
    }
}

/// An edit shows 1..200 and 701..900 of its scene.
#[test]
fn what_an_edit_leaves_out_is_not_known() {
    let mut f = Fake::new(&[(900, 40.0)], &[1.0]);
    f.rows.retain(|r| r.frame <= 200 || r.frame > 700);
    let p = all(&mut f, From::Nothing);
    let mut book = Notebook { film: "s.kiln".into(), ..Notebook::default() };
    book.put(p.block("m"));
    let known = |frames: &[i32]| book.known(frames, [480, 270], 0, "", &Default::default()).is_some();
    assert!(known(&[1, 200, 701, 900]) && !known(&[200, 201]) && !known(&[450]), "{}", book.text());
    // read again it is one stretch, as it was, and nothing is left to do
    let b = known(&[1]).then(|| book.blocks[0].clone()).unwrap();
    let q = Plan::make(&mut f, 1, &[], &[], From::Same(&b)).unwrap();
    let told = |b: &Block| b.lines.iter().map(|l| (l.name.clone(), l.frames, l.set, l.like.clone())).collect::<Vec<_>>();
    assert_eq!((q.parts.len(), q.due(0), told(&q.block("m"))), (p.parts.len(), false, told(&b)));
    // every third frame, as a strip with speed=3 plays it, is no hole
    f.rows.retain(|r| r.frame % 3 == 1);
    f.rows.truncate(60);
    assert_eq!(all(&mut f, From::Nothing).block("m").lines.len(), 1);
}

/// The stretches of a film that was changed: the change may be in any of them.
#[test]
fn each_stretch_of_a_changed_film_is_checked() {
    let film = |n: usize| {
        let ways: Vec<(i32, f32)> = (0..n).map(|i| (120, if i % 2 == 0 { 40.0 } else { 6.0 })).collect();
        Fake::new(&ways, &vec![1.0; n])
    };
    let mut f = film(8);
    let p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
    // 960 frames: five checks when it is new
    assert_eq!((p.parts.len(), (0..8).filter(|i| p.due(*i)).count()), (8, 5));
    let old = p.block("m");
    let q = Plan::make(&mut f, 2, &[], &[], From::Old(&old)).unwrap();
    assert!((0..8).all(|i| q.due(i)));
    // more than ten are tested anew
    let mut f = film(11);
    let old = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap().block("m");
    f.looked.clear();
    let q = Plan::make(&mut f, 2, &[], &[], From::Old(&old)).unwrap();
    assert!(q.parts.len() == 11 && !f.looked.is_empty());
}

/// The same film again: checks go to what was never compared, and to what a failed check made dearer.
#[test]
fn what_was_not_compared_is_next() {
    let ways: Vec<(i32, f32)> = (0..8).map(|i| (120, if i % 2 == 0 { 40.0 } else { 6.0 })).collect();
    let mut f = Fake::new(&ways, &[1.0; 8]);
    let p = all(&mut f, From::Nothing);
    let bare: Vec<bool> = p.parts.iter().map(|p| p.checks.is_empty()).collect();
    let b = p.block("m");
    let q = Plan::make(&mut f, 1, &[], &[], From::Same(&b)).unwrap();
    assert_eq!((0..8).map(|i| q.due(i)).collect::<Vec<_>>(), bare);
    assert_eq!(bare.iter().filter(|b| **b).count(), 3);
    // on another card every stretch is compared, however short the film is
    let mut other = b.clone();
    other.lines.iter_mut().flat_map(|l| &mut l.checks).for_each(|c| c.on = "metal".into());
    let q = Plan::make(&mut f, 1, &[], &[], From::Same(&other)).unwrap();
    assert!((0..8).all(|i| q.due(i) != (q.parts[i].set == Set::plain())));
    // a check that failed, and then the card was gone
    let mut f = Fake::new(&[(300, 40.0)], &[0.4]);
    let mut p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
    let was = p.parts[0].set;
    f.dark = 36.0;
    let mut g = f.clone();
    p.clone().check(&mut g, 0).1.unwrap();
    let films: Vec<usize> = (1..).zip(&g.asked).filter(|a| a.1 == "Film").map(|a| a.0).collect();
    f.fails = (films[films.len() - 1]..films[films.len() - 1] + 99).collect();
    let (found, end) = p.check(&mut f, 0);
    assert!(end.is_err() && !found.is_empty() && p.parts[0].set != was && p.parts[0].seen.is_none(), "{:?}", p.parts);
    f.fails.clear();
    let q = Plan::make(&mut f, 1, &[], &[], From::Same(&p.block("m"))).unwrap();
    assert_eq!((q.parts[0].set, q.due(0)), (p.parts[0].set, p.parts[0].set != Set::plain()));
}

/// Half of a known film is asked for, and its check says that it needs more now: so does the whole stretch.
#[test]
fn a_check_of_some_frames_counts_for_the_stretch() {
    let mut f = Fake::new(&[(400, 40.0), (400, 6.0)], &[0.4; 2]);
    let mut b = all(&mut f, From::Nothing).block("m");
    b.lines.iter_mut().flat_map(|l| &mut l.checks).for_each(|c| c.on = "metal".into());
    let was: Vec<u32> = b.lines.iter().map(|l| l.set.spp()).collect();
    let mut half = f.clone();
    half.rows.retain(|r| (500..=700).contains(&r.frame));
    let p = all(&mut half, From::Same(&b));
    let same = p.onto(&b).unwrap();
    assert_eq!(same.lines.iter().map(|l| l.set.spp()).collect::<Vec<_>>(), was);
    half.dark = 20.0;
    let p = all(&mut half, From::Same(&b));
    let new = p.onto(&b).unwrap();
    let (a, now) = (new.at(1).unwrap(), new.at(800).unwrap());
    assert!(a.set.spp() == was[0] && now.set.spp() > was[was.len() - 1] && now.set == new.at(600).unwrap().set, "{:?}", new.lines);
    assert!(now.checks.iter().any(|c| c.on == "fake" && c.seen > 1.0) && now.not.is_some() && now.secs > b.at(800).unwrap().secs);
    // of another film it says nothing
    let mut other = b.clone();
    other.lines.iter_mut().for_each(|l| l.name = format!("X{}", l.name));
    assert!(p.onto(&other).is_none());
}

#[test]
fn where_a_hand_rules_nothing_is_looked_at() {
    let hand = |frames, spp| [ByHand { name: "B".into(), frames, spp }];
    // the second half would need all samples
    let film = || Fake::new(&[(400, 40.0), (400, 6.0)], &[1.0, 40.0]);
    let mut f = film();
    let mut p = Plan::make(&mut f, 1, &[], &hand([401, 800], true), From::Nothing).unwrap();
    assert!(f.looked.iter().all(|f| *f <= 400) && p.due(0) && !p.due(1), "{:?}", f.looked);
    assert_eq!(p.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["A", "C"]);
    assert!(p.check(&mut f, 0).1.is_ok() && p.parts[0].set.spp() < 64);
    // a line that names only the poses leaves the samples to Kiln; one for a part of a stretch leaves it the rest
    let mut f = film();
    let p = Plan::make(&mut f, 1, &[], &hand([401, 800], false), From::Nothing).unwrap();
    assert!(f.looked.iter().any(|f| *f > 400) && p.parts[1].name == "C");
    let mut f = film();
    let p = all(&mut f, From::Nothing);
    let mut q = Plan::make(&mut f, 1, &[], &hand([1, 300], true), From::Old(&p.block("m"))).unwrap();
    q.check(&mut f, 0).1.unwrap();
    assert!(q.parts[0].checks.iter().all(|c| c.frame > 300));
    // all of it by hand: nothing is drawn for a test
    let mut f = Fake::new(&[(120, 40.0)], &[1.0]);
    let p = all(&mut f.clone(), From::Nothing);
    assert!(!p.parts[0].checks.is_empty());
    let q = Plan::make(&mut f, 1, &[], &hand([1, 120], true), From::Nothing).unwrap();
    assert!(!q.due(0));
}

/// The noisiest frame of the small look shows nothing in the pieces: another one is tested.
#[test]
fn a_frame_that_shows_too_little_is_not_the_test() {
    let mut f = Fake::new(&[(600, 40.0)], &[1.0]);
    f.dim = 1..250;
    f.noise[..250].iter_mut().for_each(|n| *n = 9.0);
    let p = all(&mut f, From::Nothing);
    let at = p.parts[0].seen.as_ref().unwrap().frame;
    assert!(at >= 250 && p.parts[0].set.spp() < 64 && p.parts[0].checks.iter().all(|c| c.frame >= 250), "f{at} {:?}", p.parts);
    f.dim = 0..1000;
    assert_eq!(Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap_err(), "no frame shows enough");
}

#[test]
fn a_short_film_that_shows_nothing_is_plain() {
    let mut f = Fake::new(&[(120, 40.0)], &[1.0]);
    f.black = 0..1000;
    let mut p = Plan::make(&mut f, 1, &[], &[], From::Nothing).unwrap();
    assert!(p.check(&mut f, 0).1.is_err() && !p.due(0));
    assert_eq!(spp(&p), [64]);
}

#[test]
fn short_films_and_reasons() {
    let mut f = Fake::new(&[(120, 40.0)], &[1.0]).needing(12);
    let p = all(&mut f, From::Nothing);
    assert_eq!((spp(&p), p.parts[0].checks.len(), p.parts.len()), (vec![24], 1, 1));
    assert!(!f.asked.iter().any(|a| a == "Scout"));
    let mut f = Fake::new(&[(120, 40.0)], &[1.0]).needing(48);
    let p = all(&mut f, From::Nothing);
    assert!(spp(&p)[0] > 24 && p.parts[0].checks[0].seen > 1.0, "{:?}", p.parts);
    assert_eq!(why_not(&ON, 11), Some("fewer than 12 frames"));
    assert_eq!(why_not(&ON, 12), None);
    assert_eq!(why_not(&Facts { spp_in_scene: true, ..ON }, 900), Some("spp is written in the scene"));
}

#[test]
fn a_result_is_written_read_and_used_again() {
    let mut f = Fake::new(&[(300, 40.0), (400, 6.0), (300, 40.0)], &[1.0; 3]).needing(32);
    let p = all(&mut f, From::Nothing);
    let mut book = Notebook { film: "film.kiln".into(), ..Notebook::default() };
    book.put(p.block("fake build=1"));
    let back = Notebook::parse(&book.text());
    assert_eq!(back.text(), book.text());
    let b: &Block = back.known(&[400, 500], [480, 270], 0, "", &Default::default()).unwrap();
    p.runs().iter().for_each(|r| assert_eq!(b.at(r.frames[0]).map(|l| l.set), Some(r.set)));
    assert_eq!(b.lines.iter().map(|l| l.name.as_str()).filter(|n| n.len() == 1).collect::<String>(), "ABC");

    // the same film on the same card: nothing is drawn; on another card one check for each stretch
    f.asked.clear();
    let q = all(&mut f, From::Same(b));
    assert_eq!((f.asked.iter().any(|a| a == "Trace" || a == "Film"), q.runs().len()), (false, p.runs().len()));
    let mut other = b.clone();
    other.lines.iter_mut().flat_map(|l| &mut l.checks).for_each(|c| c.on = "metal".into());
    f.asked.clear();
    let q = all(&mut f, From::Same(&other));
    assert!(f.asked.iter().filter(|a| *a == "Film").count() >= q.parts.iter().filter(|p| p.set.spp() < 64).count().min(1));
    assert!(q.parts.iter().any(|p| p.checks.iter().any(|c| c.on == "metal") && p.checks.iter().any(|c| c.on == "fake")));

    // a film that was changed: only checks; much calmer now, and it is tested anew
    f.asked.clear();
    let q = all(&mut f, From::Old(b));
    assert_eq!((spp(&q), f.asked.iter().any(|a| a == "Scout")), (spp(&p), false));
    f.dark *= 0.45;
    let q = all(&mut f, From::Old(b));
    assert!(spp(&q).iter().zip(spp(&p)).all(|(a, b)| *a <= b) && spp(&q) != spp(&p), "{:?} {:?}", spp(&q), spp(&p));
    let _ = notebook::Line::default();
}
