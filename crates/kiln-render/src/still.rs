//! `render still=auto`: a film whose camera stands still is traced in full once, then only where something changes.
//!
//! Before each frame a tiny path-traced picture with the same random numbers is made. A path that meets nothing new gives
//! the very same number as before, so its difference to the picture the ground was traced with shows what the movers
//! change: themselves, their shadows, mirror images and bounced light. What is too small for it comes from the boxes of the
//! objects whose place, pose or visibility changed. The changed blocks are traced over the clean ground, and the joined
//! picture is denoised as a whole.

use crate::motion::Thing;
use jolteon_cpu::postfx::RenderBuffers;
use jolteon_ir::{Camera, Vec3};

/// Side of a block, px.
pub(crate) const BLOCK: u32 = 16;
/// The tiny picture: this many times smaller, with so many samples.
pub(crate) const TINY: u32 = 4;
pub(crate) const TINY_SPP: u32 = 8;
/// The clean ground has this many times the samples of a frame.
pub(crate) const CLEAN: u32 = 2;
/// A changed block becomes ground again after so many frames without change.
const CALM: u8 = 3;
/// Share of the picture from which on the whole frame is traced. Measured at 960x540, 64 samples (ms): 12 % 284, 53 % 754,
/// 82 % 1085, 91 % 1196, 100 % 1308, the whole frame 1296.
pub(crate) const MOST: f32 = 0.9;
/// How much the mean of a block of the tiny picture may change, on a scale where 1 is white, and from where on the
/// blocks around it count as changed too.
const LIMIT: f32 = 0.008;
const STRONG: f32 = 0.02;
/// Around the box of an object, px.
const BORDER: f32 = 8.0;

/// A rectangle of the picture, px.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// How a frame was made ([`crate::Session::last_still`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StillStats {
    /// Share of the picture that was traced, 0..1.
    pub traced: f32,
    /// Camera samples of this frame against those of a full one, the tiny picture and new ground counted in.
    pub rays: f32,
    /// Why the whole frame was traced; `None`: only its changed parts were.
    pub whole: Option<&'static str>,
}

/// [`StillStats`] of the frames of a film.
///
/// ```
/// use kiln_render::{StillStats, StillSum};
/// let mut s = StillSum::default();
/// s.add(StillStats { traced: 1.0, rays: 2.0, whole: Some("the first frame") });
/// (0..9).for_each(|_| s.add(StillStats { traced: 0.1, rays: 0.12, whole: None }));
/// assert_eq!(s.line(), "still: 19 % of the picture traced, 3.2x less rays");
/// s.add(StillStats { traced: 1.0, rays: 1.0, whole: Some("the camera moves") });
/// assert_eq!(s.line(), "still: 26 % of the picture traced, 2.7x less rays; 1 of 11 frames in full: the camera moves");
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StillSum {
    pub frames: usize,
    traced: f32,
    rays: f32,
    /// Frames in full after a first one, by reason.
    whole: Vec<(&'static str, usize)>,
}

impl StillSum {
    pub fn add(&mut self, s: StillStats) {
        self.frames += 1;
        self.traced += s.traced;
        self.rays += s.rays;
        if let Some(why) = s.whole.filter(|w| *w != FIRST) {
            match self.whole.iter_mut().find(|w| w.0 == why) {
                Some(w) => w.1 += 1,
                None => self.whole.push((why, 1)),
            }
        }
    }

    /// One line for the reply of a render.
    pub fn line(&self) -> String {
        let (n, full) = (self.frames.max(1) as f32, self.whole.iter().map(|w| w.1).sum::<usize>());
        let why = self.whole.iter().map(|w| w.0).collect::<Vec<_>>().join("; ");
        if full > 0 && full == self.frames {
            return format!("still: off, {why}");
        }
        let more = if full > 0 { format!("; {full} of {} frames in full: {why}", self.frames) } else { String::new() };
        let rays = n / self.rays.max(1e-6);
        let rays = if rays >= 1.05 { format!("{rays:.1}x less rays") } else { "no rays saved".into() };
        format!("still: {:.0} % of the picture traced, {rays}{more}", self.traced / n * 100.0)
    }
}

/// [`StillStats::whole`] of the frame that makes the clean picture.
pub(crate) const FIRST: &str = "the first frame";

/// What of a traced picture goes into the denoiser and the passes, before both.
#[derive(Clone, Default)]
pub(crate) struct Raw {
    beauty: Vec<Vec3>,
    alpha: Vec<f32>,
    albedo: Vec<Vec3>,
    normal: Vec<Vec3>,
    depth: Vec<f32>,
}

impl Raw {
    pub fn of(b: &RenderBuffers) -> Raw {
        Raw {
            beauty: b.beauty.clone(),
            alpha: b.alpha.clone(),
            albedo: b.albedo.clone(),
            normal: b.normal.clone(),
            depth: b.depth.clone(),
        }
    }

    /// Exchange the pixels of the blocks in `take`: from here into `b`, or with `back` from `b` into here.
    pub fn copy(&mut self, b: &mut RenderBuffers, grid: Grid, take: &[bool], back: bool) {
        fn go<T: Copy>(a: &mut [T], b: &mut [T], grid: Grid, take: &[bool], back: bool) {
            for y in 0..grid.h {
                for (i, _) in take[grid.row(y)].iter().enumerate().filter(|t| *t.1) {
                    let x = i as u32 * BLOCK;
                    let at = (y * grid.w + x) as usize;
                    let r = at..at + (grid.w - x).min(BLOCK) as usize;
                    if let (Some(a), Some(b)) = (a.get_mut(r.clone()), b.get_mut(r)) {
                        if back { a.copy_from_slice(b) } else { b.copy_from_slice(a) }
                    }
                }
            }
        }
        std::thread::scope(|s| {
            s.spawn(|| go(&mut self.beauty, &mut b.beauty, grid, take, back));
            s.spawn(|| go(&mut self.albedo, &mut b.albedo, grid, take, back));
            s.spawn(|| go(&mut self.normal, &mut b.normal, grid, take, back));
            go(&mut self.alpha, &mut b.alpha, grid, take, back);
            go(&mut self.depth, &mut b.depth, grid, take, back);
        });
    }
}

/// The blocks of a picture of `w` x `h` px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Grid {
    pub w: u32,
    pub h: u32,
}

impl Grid {
    fn size(self) -> [usize; 2] {
        [self.w.div_ceil(BLOCK) as usize, self.h.div_ceil(BLOCK) as usize]
    }
    pub fn blocks(self) -> usize {
        self.size()[0] * self.size()[1]
    }
    /// The blocks that pixel row `y` runs through.
    fn row(self, y: u32) -> std::ops::Range<usize> {
        let (n, b) = (self.size()[0], (y / BLOCK) as usize);
        b * n..(b + 1) * n
    }
    /// Mark the blocks that `r` (left, top, right, bottom, px) touches, if `also` says so.
    fn mark(self, r: [f32; 4], on: &mut [bool], also: impl Fn(usize) -> bool) {
        let [n, m] = self.size();
        let to = |v: f32, max: usize| (v / BLOCK as f32).floor().clamp(0.0, max as f32) as usize;
        if r[2] < 0.0 || r[3] < 0.0 || r[0] >= self.w as f32 || r[1] >= self.h as f32 {
            return;
        }
        for y in to(r[1], m - 1)..=to(r[3], m - 1) {
            let (from, end) = (y * n + to(r[0], n - 1), y * n + to(r[2], n - 1));
            on[from..=end].iter_mut().zip(from..).for_each(|(on, i)| *on |= also(i));
        }
    }
    /// `on` and the blocks around it.
    fn wider(self, on: &[bool]) -> Vec<bool> {
        let [n, m] = self.size();
        let near = |i: usize| {
            let (x, y) = (i % n, i / n);
            (y.saturating_sub(1)..(y + 2).min(m)).any(|y| on[y * n + x.saturating_sub(1)..y * n + (x + 2).min(n)].contains(&true))
        };
        (0..on.len()).map(near).collect()
    }
    /// The blocks of `on` as `[x, y, w, h]`, px.
    pub fn tiles(self, on: &[bool]) -> Vec<[u32; 4]> {
        let n = self.size()[0];
        on.iter().enumerate().filter(|t| *t.1).map(|(i, _)| [(i % n) as u32 * BLOCK, (i / n) as u32 * BLOCK, BLOCK, BLOCK]).collect()
    }
    pub fn of_tiles(self, tiles: &[Tile]) -> Vec<bool> {
        let mut on = vec![false; self.blocks()];
        for t in tiles.iter().filter(|t| t.w > 0 && t.h > 0) {
            let end = |a: u32, b: u32| (a.saturating_add(b) - 1) as f32;
            self.mark([t.x as f32, t.y as f32, end(t.x, t.w), end(t.y, t.h)], &mut on, |_| true);
        }
        on
    }
}

/// The tiny picture, on a scale where 1 is white.
#[derive(Clone)]
pub(crate) struct Tiny {
    w: usize,
    px: Vec<[f32; 3]>,
}

impl Tiny {
    pub fn size(grid: Grid) -> [u32; 2] {
        // whole blocks, so that a tiny pixel belongs to one block
        [grid.w.div_ceil(TINY), grid.h.div_ceil(TINY)]
    }

    pub fn of(b: &RenderBuffers, exposure_ev: f32) -> Tiny {
        let k = exposure_ev.exp2();
        let f = |v: f32| {
            let v = (v * k).max(0.0);
            if v.is_finite() { v / (v + 0.18) } else { 1.0 }
        };
        Tiny { w: b.width as usize, px: b.beauty.iter().map(|c| [f(c.x), f(c.y), f(c.z)]).collect() }
    }

    /// The pixels of block `i`.
    fn block(&self, grid: Grid, i: usize) -> impl Iterator<Item = usize> + '_ {
        let (n, side) = (grid.size()[0], (BLOCK / TINY) as usize);
        let (x, y) = (i % n * side, i / n * side);
        let rows = (y..y + side).filter(move |y| y * self.w < self.px.len());
        rows.flat_map(move |y| (x..(x + side).min(self.w)).map(move |x| y * self.w + x)).filter(|p| *p < self.px.len())
    }

    /// How far the mean of block `i` is from that of `o`.
    fn diff(&self, o: &Tiny, grid: Grid, i: usize) -> f32 {
        let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
        for p in self.block(grid, i) {
            sum.iter_mut().enumerate().for_each(|(c, s)| *s += self.px[p][c] - o.px[p][c]);
            n += 1.0;
        }
        sum.iter().fold(0.0f32, |a, s| a.max(s.abs())) / n.max(1.0)
    }

    fn take(&mut self, o: &Tiny, grid: Grid, i: usize) {
        let at: Vec<usize> = self.block(grid, i).collect();
        at.into_iter().for_each(|p| self.px[p] = o.px[p]);
    }
}

/// The clean picture: what it was traced with, block by block.
pub(crate) struct Ground {
    pub grid: Grid,
    pub raw: Raw,
    pub camera: Camera,
    /// The lamps that have tracks, as they were.
    pub lamps: Vec<(u32, crate::source::LightState)>,
    /// Samples of a frame and the seed.
    pub key: (u32, u32),
    tiny: Tiny,
    last: Tiny,
    /// Where the objects were when a block was traced: its entry in `moments`.
    of: Vec<u32>,
    moments: Vec<Vec<Thing>>,
    before: Vec<Thing>,
    calm: Vec<u8>,
}

/// What to do with the blocks of a frame.
pub(crate) struct Plan {
    /// Trace anew for this frame only.
    pub changed: Vec<bool>,
    /// Calm again: trace as new ground.
    pub ground: Vec<bool>,
}

impl Ground {
    pub fn new(grid: Grid, raw: Raw, camera: Camera, key: (u32, u32), tiny: Tiny, things: Vec<Thing>) -> Ground {
        Ground {
            grid,
            raw,
            camera,
            lamps: vec![],
            key,
            last: tiny.clone(),
            tiny,
            of: vec![0; grid.blocks()],
            before: things.clone(),
            moments: vec![things],
            calm: vec![0; grid.blocks()],
        }
    }

    /// Mark the boxes of what is not the same in `a` and `b`, where it was and where it is.
    fn moved(grid: Grid, a: &[Thing], b: &[Thing], on: &mut [bool], also: impl Fn(usize) -> bool + Copy) {
        for i in 0..a.len().max(b.len()) {
            let (a, b) = (a.get(i), b.get(i));
            if a.map(|t| t.state) == b.map(|t| t.state) {
                continue;
            }
            for r in [a, b].into_iter().flatten().filter_map(|t| t.rect) {
                grid.mark([r[0] - BORDER, r[1] - BORDER, r[2] + BORDER, r[3] + BORDER], on, also);
            }
        }
    }

    pub fn plan(&mut self, tiny: Tiny, things: Vec<Thing>) -> Plan {
        let (grid, n) = (self.grid, self.grid.blocks());
        let seen: Vec<f32> = (0..n).map(|i| tiny.diff(&self.tiny, grid, i)).collect();
        // a strong change can reach on below the limit, a weak one is the end of it (or a little noise)
        let mut changed = grid.wider(&seen.iter().map(|d| *d > STRONG).collect::<Vec<_>>());
        changed.iter_mut().zip(&seen).for_each(|(c, d)| *c |= *d > LIMIT);
        for (m, then) in self.moments.iter().enumerate() {
            Self::moved(grid, then, &things, &mut changed, |i| self.of[i] == m as u32);
        }
        let mut busy: Vec<bool> = (0..n).map(|i| tiny.diff(&self.last, grid, i) > LIMIT).collect();
        Self::moved(grid, &self.before, &things, &mut busy, |_| true);
        let mut ground = vec![false; n];
        for i in 0..n {
            self.calm[i] = if changed[i] && !busy[i] { self.calm[i].saturating_add(1) } else { 0 };
            if self.calm[i] >= CALM {
                (ground[i], changed[i], self.calm[i]) = (true, false, 0);
                self.tiny.take(&tiny, grid, i);
                self.of[i] = self.moments.len() as u32;
            }
        }
        if ground.contains(&true) {
            self.moments.push(things.clone());
            self.forget();
        }
        (self.last, self.before) = (tiny, things);
        Plan { changed, ground }
    }

    /// Drop the moments no block comes from any more.
    fn forget(&mut self) {
        let mut used = vec![false; self.moments.len()];
        self.of.iter().for_each(|m| used[*m as usize] = true);
        let to: Vec<u32> = (0..used.len()).map(|i| used[..i].iter().filter(|u| **u).count() as u32).collect();
        self.of.iter_mut().for_each(|m| *m = to[*m as usize]);
        let mut u = used.into_iter();
        self.moments.retain(|_| u.next().unwrap_or(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Grid = Grid { w: 100, h: 50 };

    fn tiny(at: Option<usize>) -> Tiny {
        let [w, h] = Tiny::size(G).map(|v| v as usize);
        let mut px = vec![[0.5; 3]; w * h];
        at.into_iter().for_each(|i| px[i] = [0.9; 3]);
        Tiny { w, px }
    }

    fn thing(x: f32) -> Vec<Thing> {
        vec![Thing { state: x.to_bits().into(), rect: Some([x, 5.0, x + 1.0, 6.0]) }]
    }

    #[test]
    fn a_change_is_found_goes_back_to_the_clean_ground_and_becomes_ground_when_calm() {
        let [w, h] = Tiny::size(G);
        let b = RenderBuffers::new(G.w, G.h, 0);
        let mut g = Ground::new(G, Raw::of(&b), Camera::default(), (8, 1), tiny(None), thing(0.0));
        let count = |v: &[bool]| v.iter().filter(|v| **v).count();
        let p = g.plan(tiny(None), thing(0.0));
        assert_eq!((count(&p.changed), count(&p.ground)), (0, 0));
        // one bright pixel in the last corner: its block and the three around it
        let p = g.plan(tiny(Some((w * h - 1) as usize)), thing(0.0));
        assert_eq!((count(&p.changed), count(&p.ground)), (4, 0));
        assert!(p.changed[G.blocks() - 1]);
        // gone again: nothing to trace, the clean block comes back
        assert_eq!(count(&g.plan(tiny(None), thing(0.0)).changed), 0);
        // a thing the tiny picture does not show: where it was and where it is
        let p = g.plan(tiny(None), thing(70.0));
        assert_eq!(p.changed.iter().enumerate().filter(|c| *c.1).map(|c| c.0).collect::<Vec<_>>(), [0, 3, 4]);
        // it stays there: ground after three calm frames, then nothing is left to do
        assert!((0..2).all(|_| count(&g.plan(tiny(None), thing(70.0)).changed) == 3));
        let p = g.plan(tiny(None), thing(70.0));
        assert_eq!((count(&p.changed), count(&p.ground)), (0, 3));
        assert_eq!(count(&g.plan(tiny(None), thing(70.0)).changed), 0);
        // and back: only the blocks that were traced with it there
        assert_eq!(count(&g.plan(tiny(None), thing(0.0)).changed), 3);
        assert_eq!(G.tiles(&p.ground)[0], [0, 0, 16, 16]);
        assert_eq!(count(&G.of_tiles(&[Tile { x: 15, y: 0, w: 2, h: 16 }])), 2);
    }

    #[test]
    fn blocks_are_copied_to_the_edge_of_the_picture() {
        let (mut a, mut b) = (RenderBuffers::new(G.w, G.h, 0), RenderBuffers::new(G.w, G.h, 0));
        a.beauty.fill(Vec3::new(1.0, 1.0, 1.0));
        b.beauty.fill(Vec3::ZERO);
        let mut on = vec![false; G.blocks()];
        on[G.blocks() - 1] = true;
        Raw::of(&a).copy(&mut b, G, &on, false);
        // the last block is 4 x 2 px
        assert_eq!(b.beauty.iter().filter(|c| c.x > 0.0).count(), 8);
        assert!(b.beauty[(G.w * G.h - 1) as usize].x > 0.0);
    }
}
