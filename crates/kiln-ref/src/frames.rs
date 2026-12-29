// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! Every frame of a film in numbers, in one pass: light, tint, colours, sharpness, and how the picture moved from the frame before.
use crate::walk::Pairs;
use crate::way::{step, Step};
use kiln_io::reel;
use kiln_io::seen::Shown;
use kiln_track::klt::{moved, pyramid, Img};
use kiln_track::video::Clip;
use rayon::prelude::*;
use std::io::Read as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Longer side of the frames that are measured.
pub const SIDE: usize = 640;
/// Fields across the longer side, each with one point that is followed.
const POINTS: usize = 18;

/// An open film that gives its frames one after the other.
pub struct Film {
    pub w: usize,
    pub h: usize,
    child: Child,
}

/// Which frames, and how they come.
#[derive(Clone, Copy, Debug)]
pub struct Want {
    /// Frames in a second.
    pub fps: f64,
    /// The first one, and how many at most.
    pub first: usize,
    pub count: usize,
    /// Which part of the frame counts: x and y of its corner, width and height, in parts of the frame's ([`kiln_io::seen::window`]).
    pub keep: [f64; 4],
    /// Their size, both sides even.
    pub size: [usize; 2],
}

/// The part `keep` of `clip`, at most `side` long, both sides even.
pub fn fitted(clip: &Clip, keep: [f64; 4], side: usize) -> [usize; 2] {
    let (w, h) = (clip.full[0] as f64 * keep[2], clip.full[1] as f64 * keep[3]);
    let k = (side as f64 / w.max(h)).min(1.0);
    [w, h].map(|n| ((n * k / 2.0).round() as usize * 2).max(2))
}

impl Film {
    pub fn open(path: &Path, want: &Want) -> Result<Film, String> {
        let [w, h] = want.size;
        let from = kiln_io::pano::unsaid(path).map_or(String::new(), |m| format!("in_color_matrix={m}:"));
        let [x, y, wide, high] = want.keep;
        let cut = if wide.min(high) < 0.999 { format!("crop=iw*{wide:.5}:ih*{high:.5}:iw*{x:.5}:ih*{y:.5},") } else { String::new() };
        // frame n is what is seen n / fps seconds after the start, wherever the reading begins: it jumps half a frame early, so that the
        // frame itself is still there, and `fps` gets the time without that half
        let back = if want.first > 0 { format!("setpts=PTS-0.5/({}*TB),", want.fps) } else { String::new() };
        let vf = format!("{back}fps={}:start_time=0,{cut}scale={w}:{h}:flags=area:{from}out_range=full,format=rgb24", want.fps);
        let mut c = Command::new("ffmpeg");
        c.args(["-v", "error", "-nostdin"]);
        if want.first > 0 {
            c.args(["-ss", &format!("{:.6}", (want.first as f64 - 0.5) / want.fps)]);
        }
        let child = c
            .arg("-i")
            .arg(path)
            .args(["-an", "-sn", "-vf", &vf, "-frames:v", &want.count.to_string(), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg reads a film, and it does not start: {e}"))?;
        Ok(Film { w, h, child })
    }

    /// The next frames, at most `n`; none at the end.
    pub fn next(&mut self, n: usize) -> Vec<Shown> {
        let mut out = vec![];
        let Some(from) = self.child.stdout.as_mut() else { return out };
        let mut b = vec![0u8; self.w * self.h * 3];
        while out.len() < n && from.read_exact(&mut b).is_ok() {
            out.push(Shown { w: self.w, h: self.h, px: b.as_chunks::<3>().0.to_vec() });
        }
        out
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// CIE Lab of many shown colours: the same as [`kiln_io::seen::lab`], the slow parts from tables.
pub struct Labs {
    lin: [f32; 256],
    /// The cube root at so many steps from 0 to 1.
    root: Vec<f32>,
}

const ROOTS: usize = 4096;

impl Default for Labs {
    fn default() -> Labs {
        let lin = |i: usize| {
            let x = i as f32 / 255.0;
            if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
        };
        let root = |i: usize| {
            let x = i as f32 / ROOTS as f32;
            if x > 0.008856 { x.cbrt() } else { 7.787 * x + 16.0 / 116.0 }
        };
        Labs { lin: std::array::from_fn(lin), root: (0..ROOTS + 2).map(root).collect() }
    }
}

impl Labs {
    pub fn of(&self, c: [u8; 3]) -> [f32; 3] {
        self.lab(c.map(|x| self.lin[usize::from(x)]))
    }

    /// The same of a colour between the steps, 0 to 255.
    pub fn at(&self, c: [f32; 3]) -> [f32; 3] {
        self.lab(self.light(c))
    }

    /// How much light a shown colour is, 0 to 1.
    pub fn light(&self, c: [f32; 3]) -> [f32; 3] {
        c.map(|x| {
            let i = (x.max(0.0) as usize).min(254);
            self.lin[i] + (self.lin[i + 1] - self.lin[i]) * (x - i as f32).clamp(0.0, 1.0)
        })
    }

    fn lab(&self, l: [f32; 3]) -> [f32; 3] {
        let f = |x: f32| {
            let x = x * ROOTS as f32;
            let i = (x as usize).min(ROOTS);
            self.root[i] + (self.root[i + 1] - self.root[i]) * (x - i as f32)
        };
        let x = f((0.4124 * l[0] + 0.3576 * l[1] + 0.1805 * l[2]) / 0.9505);
        let y = f(0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]);
        let z = f((0.0193 * l[0] + 0.1192 * l[1] + 0.9505 * l[2]) / 1.089);
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }
}

/// Steps of a curve, and of each side of the tint plot.
pub const BINS: usize = 64;
pub const TINTS: usize = 48;
/// The tint plot goes from minus this to plus this, Lab a and b.
pub const TINT: f32 = 60.0;

/// How often each brightness, red, green, blue and tint is there: the colour graph of one or many frames.
#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    /// Lab L, then shown red, green, blue, dark to light.
    pub curves: [[u32; BINS]; 4],
    pub tints: Vec<u32>,
}

impl Default for Graph {
    fn default() -> Graph {
        Graph { curves: [[0; BINS]; 4], tints: vec![0; TINTS * TINTS] }
    }
}

impl Graph {
    pub fn add(&mut self, c: [u8; 3], lab: [f32; 3]) {
        self.curves[0][((lab[0] / 100.0 * BINS as f32) as usize).min(BINS - 1)] += 1;
        (0..3).for_each(|k| self.curves[k + 1][usize::from(c[k]) * BINS / 256] += 1);
        // green to red goes right, blue to yellow goes up
        let at = |x: f32| (((x / TINT + 1.0) / 2.0 * TINTS as f32) as i32).clamp(0, TINTS as i32 - 1) as usize;
        self.tints[at(-lab[2]) * TINTS + at(lab[1])] += 1;
    }

    pub fn join(&mut self, o: &Graph) {
        for (a, b) in self.curves.iter_mut().flatten().zip(o.curves.iter().flatten()) {
            *a += b;
        }
        self.tints.iter_mut().zip(&o.tints).for_each(|(a, b)| *a += b);
    }

    /// The step of curve `k` under which the share `q` lies, 0..1.
    pub fn under(&self, k: usize, q: f64) -> f64 {
        let all: u32 = self.curves[k].iter().sum();
        let goal = q * f64::from(all);
        let mut sum = 0.0;
        for (i, n) in self.curves[k].iter().enumerate() {
            let n = f64::from(*n);
            if sum + n >= goal && n > 0.0 {
                return (i as f64 + (goal - sum) / n) / BINS as f64;
            }
            sum += n;
        }
        1.0
    }
}

/// One frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Lab L under which 10, 50 and 90 % of it lie.
    pub light: [f32; 3],
    /// Its mean Lab a and b, and how strong its colours are.
    pub tint: [f32; 2],
    pub strength: f32,
    /// How far each pixel is from the frame before, on the average, Lab.
    pub change: f32,
    /// Detail: the mean of how far a pixel is from its neighbours.
    pub sharp: f32,
    pub step: Step,
}

/// How many numbers a frame is.
pub const NUMBERS: usize = 13;

impl Frame {
    /// To be kept in a file, and back.
    pub fn numbers(&self) -> [f32; NUMBERS] {
        let ([a, b, c], [d, e], s) = (self.light, self.tint, &self.step);
        [a, b, c, d, e, self.strength, self.change, self.sharp, s.dx as f32, s.dy as f32, (s.scale - 1.0) as f32, s.turn as f32, s.share as f32]
    }

    pub fn of(v: &[f32; NUMBERS]) -> Frame {
        let [a, b, c, d, e, strength, change, sharp, step @ ..] = *v;
        let [dx, dy, scale, turn, share] = step.map(f64::from);
        Frame { light: [a, b, c], tint: [d, e], strength, change, sharp, step: Step { dx, dy, scale: scale + 1.0, turn, share } }
    }
}

/// What one pass over a film gives.
#[derive(Clone, Debug, Default)]
pub struct Measured {
    pub frames: Vec<Frame>,
    /// The colour graph of each frame.
    pub graphs: Vec<Graph>,
    /// The points followed into each frame from the one before.
    pub pairs: Vec<Pairs>,
    /// Small pictures to find the cuts in, so many a second.
    pub small: Vec<Shown>,
    pub rate: f64,
}

/// Every third pixel both ways stands for the frame.
const EACH: usize = 3;
/// A change under it is none, Lab.
const SAME: f32 = 0.05;

pub struct Read {
    pub frame: Frame,
    graph: Graph,
    labs: Vec<[f32; 3]>,
    greys: Vec<Img>,
}

/// How `b`, the frame after `a`, differs from it, and how the picture moved. `points`: so many are followed both ways.
pub fn after(a: &Read, b: &Read, points: usize) -> (f32, Step, Pairs) {
    let change = a.labs.iter().zip(&b.labs).map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()).sum::<f32>();
    let change = change / a.labs.len().max(1) as f32;
    let v = moved(&a.greys, &b.greys, points);
    // a frame that comes twice, or black after black: nothing to follow, and still it is known that nothing moved
    let step = if change < SAME { Step { share: 1.0, ..Step::STILL } } else { step(&v, b.greys[0].w, b.greys[0].h) };
    (change, step, v.iter().map(|(p, q)| [p[0], p[1], q[0], q[1]].map(|x| x as f32)).collect())
}

pub fn read(s: &Shown, labs: &Labs) -> Read {
    let mut graph = Graph::default();
    let mut v = Vec::with_capacity(s.px.len() / EACH / EACH + 1);
    for y in (EACH / 2..s.h).step_by(EACH) {
        for x in (EACH / 2..s.w).step_by(EACH) {
            let c = s.px[y * s.w + x];
            let l = labs.of(c);
            graph.add(c, l);
            v.push(l);
        }
    }
    let n = v.len().max(1) as f32;
    let mut light: Vec<f32> = v.iter().map(|c| c[0]).collect();
    let mut rank = |q: f32| {
        let at = ((light.len().max(1) - 1) as f32 * q) as usize;
        if light.is_empty() { 0.0 } else { *light.select_nth_unstable_by(at, f32::total_cmp).1 }
    };
    let light = [rank(0.1), rank(0.5), rank(0.9)];
    let mean = |f: &dyn Fn(&[f32; 3]) -> f32| v.iter().map(f).sum::<f32>() / n;
    let px: Vec<f32> = s.px.iter().map(|c| 0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])).collect();
    let mut sharp = 0.0;
    for y in (1..s.h - 1).step_by(2) {
        let i = y * s.w;
        sharp += (i + 1..i + s.w - 1).map(|i| (4.0 * px[i] - px[i - 1] - px[i + 1] - px[i - s.w] - px[i + s.w]).abs()).sum::<f32>();
    }
    Read {
        frame: Frame {
            light,
            tint: [mean(&|c| c[1]), mean(&|c| c[2])],
            strength: mean(&|c| c[1].hypot(c[2])),
            change: 0.0,
            sharp: sharp / (px.len() as f32 / 2.0),
            step: Step::STILL,
        },
        graph,
        labs: v,
        greys: pyramid(Img { w: s.w, h: s.h, px }),
    }
}

/// One picture alone.
pub fn still(s: &Shown) -> (Frame, Graph) {
    let r = read(s, &Labs::default());
    (r.frame, r.graph)
}

/// Every frame that `want` asks for. `say`: called with how many are done.
pub fn measure(path: &Path, want: &Want, say: &(dyn Fn(usize) + Sync)) -> Result<Measured, String> {
    let mut film = Film::open(path, want)?;
    let labs = Labs::default();
    let batch = 2 * rayon::current_num_threads().clamp(2, 16);
    let mut last: Option<Read> = None;
    let (wide, rate) = (reel::SMALL.0[0], reel::SMALL.1.min(want.fps));
    let mut out = Measured { rate, ..Measured::default() };
    // the frame nearest to each twelfth of a second
    let small = |i: usize| ((i as f64 * rate / want.fps).round() * want.fps / rate).round() as usize == i;
    let mut add = |px: Vec<Shown>| {
        let at = out.frames.len();
        let mut new: Vec<Read> = px.par_iter().map(|s| read(s, &labs)).collect();
        out.small.extend(px.into_iter().enumerate().filter(|(i, _)| small(at + i)).map(|(_, s)| s.fit(wide)));
        let steps: Vec<(f32, Step, Pairs)> = (0..new.len())
            .into_par_iter()
            .map(|i| {
                let Some(a) = (if i == 0 { last.as_ref() } else { new.get(i - 1) }) else { return (0.0, Step::STILL, vec![]) };
                after(a, &new[i], POINTS)
            })
            .collect();
        for (r, (change, step, pairs)) in new.iter_mut().zip(steps) {
            r.frame.change = change;
            r.frame.step = step;
            out.pairs.push(pairs);
        }
        out.frames.extend(new.iter().map(|r| r.frame));
        out.graphs.extend(new.iter_mut().map(|r| std::mem::take(&mut r.graph)));
        last = new.pop();
        say(out.frames.len());
    };
    std::thread::scope(|s| {
        // the next frames come while these are measured
        let (to, come) = std::sync::mpsc::sync_channel(1);
        s.spawn(move || {
            loop {
                let px = film.next(batch);
                if px.is_empty() || to.send(px).is_err() {
                    break;
                }
            }
        });
        come.into_iter().for_each(&mut add);
    });
    if out.frames.is_empty() { Err(format!("{}: there is no picture in it", path.display())) } else { Ok(out) }
}

/// New pictures a second that drawn or stepped movement has, and old films.
const BEATS: [f64; 13] = [5.0, 6.0, 7.5, 8.0, 10.0, 12.0, 12.5, 15.0, 16.0, 18.0, 20.0, 24.0, 25.0];
/// Frames where a new picture should come change more than those between them, by this part of what changes most there. In 60 shots of
/// drawn films and of films made at another rate that was 0.38 to 0.95, in 90 smooth ones 0.29 at most.
const STEADY: f32 = 0.35;

/// How many new pictures a second a shot has, where not every frame is one: movement that is drawn or goes in steps (12 of 24 are "on
/// twos"), or a film made at another rate. None: every frame is new, little moves, or there is no steady beat. The copies need not be
/// still: dust and grain may go on over them.
pub fn beat(v: &[Frame], fps: f64) -> Option<f64> {
    let c: Vec<f32> = v.iter().skip(1).map(|f| f.change).collect();
    let fps = fps.round();
    let mut all: Vec<(f32, f64)> = BEATS
        .into_iter()
        .filter(|new| fps / new > 1.1)
        .filter_map(|new| {
            // frames that a picture stands for, whole or not
            let g = fps / new;
            let near = g.ceil() as usize;
            let part: Vec<Option<f32>> = (0..c.len())
                .map(|i| {
                    let most = c[i.saturating_sub(near)..(i + near + 1).min(c.len())].iter().copied().fold(0.0, f32::max);
                    (most > SAME).then(|| c[i] / most)
                })
                .collect();
            // it may begin anywhere between two of its pictures
            let best = (0..(g * 12.0) as usize).filter_map(|p| {
                let at = |i: usize| ((i as f64 + p as f64 / 12.0) / g).floor();
                let mut sum = [[0.0f32; 2]; 2];
                for (i, x) in part.iter().enumerate().filter_map(|(i, x)| Some((i, (*x)?))) {
                    let s = &mut sum[usize::from(at(i + 1) > at(i))];
                    *s = [s[0] + x, s[1] + 1.0];
                }
                (sum[1][1] >= 6.0 && sum[0][1] >= 3.0).then(|| sum[1][0] / sum[1][1] - sum[0][0] / sum[0][1])
            });
            best.max_by(f32::total_cmp).map(|s| (if g.fract() == 0.0 { s + 0.03 } else { s }, new))
        })
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    // two that fit as well as each other: too short to say
    let (best, next) = (*all.first()?, all.get(1).map_or(0.0, |n| n.0));
    (c.iter().copied().fold(0.0, f32::max) > 0.3 && best.0 > STEADY && best.0 > next + 0.05).then_some(best.1)
}

/// What [`beat`] says, in words.
pub fn rhythm(new: Option<f64>, fps: f64) -> String {
    let Some(new) = new else { return "no steady steps".into() };
    let (g, rate) = (fps.round() / new, rate(Some(new), fps));
    // of so many frames one is a copy
    let copy = g / (g - 1.0);
    if g.fract() == 0.0 {
        format!("each picture stands for {g} frames, {rate} new ones a second")
    } else if g < 2.0 && (copy - copy.round()).abs() < 0.01 {
        format!("every {copy:.0}. frame is a copy of the one before it, so it was made at {rate} a second")
    } else {
        format!("{rate} new pictures a second, each stands for {} or {} frames", g.floor(), g.ceil())
    }
}

/// The same for the real film, with the line that makes ours go like it.
pub fn paced(new: Option<f64>, fps: f64) -> String {
    format!("{}: `timeline fps={}`", rhythm(new, fps), rate(new, fps))
}

/// New pictures a second as the file counts them, 23.98 and not 24.
fn rate(new: Option<f64>, fps: f64) -> f64 {
    (new.map_or(fps, |n| n * fps / fps.round()) * 100.0).round() / 100.0
}

/// `frames.csv`: a line for every frame.
pub fn table(all: &[Frame], first: usize, fps: f64, shot: &dyn Fn(usize) -> usize) -> String {
    let mut t = String::from("frame,second,shot,light10,light50,light90,tint_a,tint_b,colour,change,sharp,dx,dy,scale,turn_deg,share\n");
    for (i, f) in all.iter().enumerate() {
        let s = &f.step;
        t += &format!(
            "{},{:.3},{},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.2},{:.2},{:.2},{:.2},{:.5},{:.3},{:.2}\n",
            first + i, (first + i) as f64 / fps, shot(i), f.light[0], f.light[1], f.light[2], f.tint[0], f.tint[1], f.strength, f.change, f.sharp,
            s.dx, s.dy, s.scale, s.turn.to_degrees(), s.share
        );
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_io::seen::WHOLE;

    #[test]
    fn the_table_gives_the_same_colours_as_the_long_way() {
        let l = Labs::default();
        for c in [[0, 0, 0], [255, 255, 255], [200, 30, 90], [12, 240, 7], [3, 4, 5]] {
            let (a, b) = (l.of(c), kiln_io::seen::lab(c));
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 0.01), "{c:?} {a:?} {b:?}");
        }
    }

    #[test]
    fn a_frame_comes_back_from_its_numbers() {
        let step = Step { dx: 1.5, dy: -0.25, scale: 1.0 + 2f64.powi(-12), turn: 0.125, share: 0.5 };
        let f = Frame { light: [1.0, 2.0, 3.0], tint: [4.0, 5.0], strength: 6.0, change: 7.0, sharp: 8.0, step };
        assert_eq!(Frame::of(&f.numbers()), f);
    }

    #[test]
    fn a_graph_says_where_the_light_is() {
        let l = Labs::default();
        let mut g = Graph::default();
        for i in 0..1000 {
            let c = if i < 900 { [30, 30, 30] } else { [250, 120, 20] };
            g.add(c, l.of(c));
        }
        let dark = f64::from(l.of([30, 30, 30])[0]) / 100.0;
        assert!((g.under(0, 0.5) - dark).abs() < 0.02 && g.under(1, 0.95) > 0.9 && g.under(3, 0.95) < 0.2, "{} {}", g.under(0, 0.5), g.under(1, 0.95));
        // orange lies right of the middle and above it
        let at = g.tints.iter().enumerate().filter(|t| *t.1 == 100).map(|t| (t.0 % TINTS, t.0 / TINTS)).next().unwrap();
        assert!(at.0 > TINTS / 2 && at.1 < TINTS / 2, "{at:?}");
        let mut two = g.clone();
        two.join(&g);
        assert_eq!(two.curves[0].iter().sum::<u32>(), 2000);
    }

    #[test]
    fn frames_fit_without_their_bars() {
        let c = Clip { full: [1920, 1080], fps: 25.0, long: 4.0, sound: false };
        assert_eq!(fitted(&c, WHOLE, 640), [640, 360]);
        assert_eq!(fitted(&c, [0.0, 0.125, 1.0, 0.75], 640), [640, 270]);
        assert_eq!(fitted(&Clip { full: [1080, 1920], ..c }, WHOLE, 480), [270, 480]);
        assert_eq!(fitted(&Clip { full: [320, 200], ..c }, WHOLE, 640), [320, 200]);
    }

    #[test]
    fn a_frame_is_the_same_from_the_middle_of_a_film() {
        let d = std::env::temp_dir().join(format!("kiln-ref-seek-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for (name, rate, codec, fps) in [("a.mp4", "24", "mpeg4", 24.0), ("b.mkv", "24000/1001", "ffv1", 24000.0 / 1001.0), ("c.mp4", "50", "mpeg4", 24.0), ("d.mkv", "30", "ffv1", 24.0)] {
            // every frame is lighter than the one before it
            let from = format!("color=black:s=64x36:r={rate}:d=2.6,geq=lum='20+80*T':cb=128:cr=128");
            let film = d.join(name);
            let made = Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", &from, "-c:v", codec, "-q:v", "2", "-pix_fmt", "yuv420p"]).arg(&film).status().unwrap();
            assert!(made.success(), "{name}");
            let read = |first: usize, count: usize| -> Vec<f32> {
                let mut f = Film::open(&film, &Want { fps, first, count, keep: WHOLE, size: [64, 36] }).unwrap();
                f.next(count).iter().map(|s| s.px.iter().map(|c| f32::from(c[1])).sum::<f32>() / s.px.len() as f32).collect()
            };
            let all = read(0, 60);
            assert!(all.len() == 60 && all.windows(2).all(|w| w[1] > w[0] + 1.5), "{name}: {all:?}");
            for first in [1, 2, 7, 30, 31] {
                let part = read(first, 5);
                assert!(part.len() == 5 && part.iter().zip(&all[first..]).all(|(a, b)| (a - b).abs() < 1.0), "{name} from {first}: {part:?}, {:?}", &all[first..first + 5]);
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_steady_beat_is_found_and_told() {
        let film = |n: usize, of: &dyn Fn(usize) -> f32| -> Vec<Frame> { (0..n).map(|i| Frame { change: of(i), ..Frame::of(&[0.0; NUMBERS]) }).collect() };
        // faster and slower, as a hand draws it; over the copies dust goes on
        let pose = |i: usize| 2.0 + 1.6 * (i as f32 * 0.7).sin();
        let on = |g: f64| move |i: usize| if ((i as f64 + 0.4) / g).floor() > ((i as f64 - 0.6) / g).floor() { pose(i) } else { 0.25 + 0.1 * (i as f32 * 2.1).cos() };
        for (g, fps, new, said) in [
            (2.0, 24.0, 12.0, "each picture stands for 2 frames, 12 new ones a second"),
            (3.0, 24000.0 / 1001.0, 8.0, "each picture stands for 3 frames, 7.99 new ones a second"),
            (2.4, 24.0, 10.0, "10 new pictures a second, each stands for 2 or 3 frames"),
            (1.25, 30.0, 24.0, "every 5. frame is a copy of the one before it, so it was made at 24 a second"),
        ] {
            assert_eq!(beat(&film(50, &on(g)), fps), Some(new));
            assert_eq!(rhythm(Some(new), fps), said);
        }
        assert!(paced(Some(8.0), 24000.0 / 1001.0).ends_with("a second: `timeline fps=7.99`"));
        assert_eq!(paced(None, 30000.0 / 1001.0), "no steady steps: `timeline fps=29.97`");
        // smooth, still, too short
        assert_eq!([beat(&film(60, &pose), 24.0), beat(&film(60, &|_| 0.02), 24.0), beat(&film(9, &on(2.4)), 24.0)], [None; 3]);
    }
}
