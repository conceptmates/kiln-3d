//! kiln patch k143: path-trace only some rectangles of a picture. A pixel's ray, random numbers and place in the
//! output depend only on where it is in the whole picture, so a piece dispatched at its offset gets the very samples it
//! has in the whole picture. The offset is Vulkan's dispatch base, which every path tracer there is built for. On
//! Metal it is a constant at buffer 30, which needs a pipeline of its own: made at the first use, so that nobody else
//! waits for it and the whole-picture one stays as it is.

use super::kiln_mat::Pass;
use super::{Arg, ComputePipeline, GpuContext};
#[cfg(target_os = "macos")]
use std::cell::OnceCell;
use std::cell::{Cell, RefCell};

/// `[x, y, w, h]` in pixels, or in dispatch positions.
type Rect = [usize; 4];

/// Side of a workgroup of the path tracer.
const GROUP: usize = 8;

/// Sees and may change a path-traced picture before it is denoised.
pub type RawHook = Box<dyn FnMut(&mut jolteon_cpu::postfx::RenderBuffers)>;

/// kiln patch w03: Windows takes the card away from a program whose submission runs for some seconds (TDR), however many
/// dispatches it is made of, and a whole picture at 128 samples can take longer. So the path tracer goes out in parts there.
pub(crate) const SHORT: bool = cfg!(windows);
/// Seconds of a part. At its end the card waits some milliseconds for the last pixels.
const PART_SECONDS: f64 = 0.2;
/// Samples of the first part, whatever it holds: a second of a breaking wave on an RTX 3050 Laptop.
const PART_FIRST: f64 = 5e5;
/// Samples of a block, but never fewer than 64 x 64 pixels: small dispatches leave most of the card idle (blocks of 24 x 24 took
/// 1.4 times as long).
const BLOCK: f64 = 2.6e5;

/// `rects` with `samples` for each position, in parts: `submit(blocks)` tells how many seconds one took. Water can take some
/// hundred times as long as the sky above it, so every part has blocks from all over the picture: all of them are alike, and the
/// first small ones tell how large the others may be. `seconds`: what all of it takes at most, when that is known.
pub(crate) fn in_parts(rects: &[Rect], samples: f64, seconds: Option<f64>, submit: &mut dyn FnMut(Vec<Rect>) -> Result<f64, String>) -> Result<(), String> {
    if rects.is_empty() {
        return Ok(()); // no part would mean the whole picture
    }
    let all = samples * rects.iter().map(|r| r[2] * r[3]).sum::<usize>() as f64;
    let mut size = seconds.map_or(PART_FIRST, |s| all * PART_SECONDS / s);
    if all <= size {
        return submit(rects.to_vec()).map(|_| ());
    }
    let side = (((BLOCK / samples).sqrt() / GROUP as f64) as usize * GROUP).max(64);
    let cut = |r: &Rect| {
        let [x, y, w, h] = *r;
        (0..h).step_by(side).flat_map(move |b| (0..w).step_by(side).map(move |a| [x + a, y + b, side.min(w - a), side.min(h - b)]))
    };
    let blocks: Vec<Rect> = rects.iter().flat_map(cut).collect();
    let n = blocks.len();
    // steps of the golden ratio come to every block once and are spread evenly at any time
    let gcd = |mut a: usize, mut b: usize| {
        while b > 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let step = ((n as f64 * 0.618) as usize..).find(|s| gcd(*s, n) == 1).unwrap_or(1);
    let (mut next, mut done, mut took) = (0, 0.0, 0.0);
    while next < n {
        let (mut part, mut has) = (vec![], 0.0);
        while next < n {
            let b = blocks[next * step % n];
            let more = samples * (b[2] * b[3]) as f64;
            if !part.is_empty() && has + 0.5 * more > size {
                break;
            }
            has += more;
            part.push(b);
            next += 1;
        }
        took += submit(part)?;
        done += has;
        size = (2.0 * size).min(done / took * PART_SECONDS);
    }
    Ok(())
}

/// The most samples of a pixel in one submission, for water on Windows. They run one after the other, and in a breaking wave 128 of them take more than a
/// second for a single pixel: there no part of the picture is small enough.
pub(crate) fn most_samples(scene: &jolteon_ir::Scene) -> u32 {
    let water = SHORT && crate::upload::PARTS.iter().any(|p| p.0 == "water" && p.1(scene));
    if water { 8 } else { u32::MAX }
}

/// `fast` puts every sample of a picture into one chain of passes, some seconds of work at 3840 x 2160. On Windows it is cut between
/// passes, where each waits for the one before anyway, and a pass that takes long by itself goes out in parts.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) struct Chain {
    /// Pixels in a second, over all passes of the last chain.
    speed: Cell<f64>,
    /// Seconds for a pixel of the last pass that went out alone; not a number = not known.
    pixel: Cell<f64>,
}

impl Default for Chain {
    fn default() -> Self {
        Self { speed: Cell::new(2e8), pixel: Cell::new(f64::NAN) }
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
impl Chain {
    /// `passes`: pixels, and whether it can go out in parts. `submit(which)` does some of them whole, `alone(which, seconds)` one in
    /// parts that takes about `seconds`; both tell how many it took.
    pub(crate) fn run(
        &self,
        passes: &[(f64, bool)],
        submit: &mut dyn FnMut(std::ops::Range<usize>) -> Result<f64, String>,
        alone: &mut dyn FnMut(usize, Option<f64>) -> Result<f64, String>,
    ) -> Result<(), String> {
        if !SHORT {
            return submit(0..passes.len()).map(|_| ());
        }
        // the last chain may have been of an easier scene: there is room for one that is some ten times as heavy
        let mut doubt = 10.0;
        let long = |i: usize| passes[i].1 && !(self.pixel.get() * passes[i].0 <= PART_SECONDS * 0.1);
        let mut size = self.speed.get() * PART_SECONDS / 4.0;
        let (mut next, mut done, mut took) = (0, 0.0, 0.0);
        while next < passes.len() {
            if long(next) {
                let known = Some(doubt * self.pixel.get() * passes[next].0).filter(|s| *s > 0.0);
                doubt = 1.0;
                self.pixel.set(alone(next, known)? / passes[next].0);
                next += 1;
                continue;
            }
            let (from, mut has) = (next, 0.0);
            while next < passes.len() && (next == from || has + 0.5 * passes[next].0 <= size && !long(next)) {
                has += passes[next].0;
                next += 1;
            }
            let seconds = submit(from..next)?;
            if seconds > PART_SECONDS * 2.0 {
                self.pixel.set(f64::NAN);
            }
            (done, took) = (done + has, took + seconds);
            size = (2.0 * size).min(done / took * PART_SECONDS);
        }
        if took > 0.0 {
            self.speed.set(done / took);
        }
        Ok(())
    }
}

/// Samples for each position of a dispatch of the path tracer with `args` (the 14th are the frame's numbers).
pub(crate) fn samples(args: &[Arg<'_>]) -> f64 {
    let Some(Arg::Buffer(b)) = args.get(13) else { return 1.0 };
    let fp = b.as_slice::<crate::upload::GpuFrameParams>(1)[0];
    let [from, to, _, on] = fp.kiln_mb;
    f64::from(if on & 1 == 1 { to - from } else { fp.dims_spp_bounces[2] }.max(1))
}

#[derive(Default)]
pub(crate) struct Tiles {
    /// In pixels; `None` = the whole picture.
    want: RefCell<Option<Vec<Rect>>>,
    /// Pixels per dispatch position, more than one while motion blur takes turns between neighbours (k80).
    step: Cell<Option<(usize, usize)>>,
    /// Gets every raw picture of the path tracer.
    raw: RefCell<Option<RawHook>>,
    /// One per `upload::BUILDS`.
    #[cfg(target_os = "macos")]
    pso: [OnceCell<ComputePipeline>; crate::upload::BUILDS.len()],
}

/// The workgroups that `want` touches in a dispatch of `w` x `h` positions with `step` pixels each, as rectangles that do
/// not overlap: a pixel traced twice would count its samples twice.
fn cover(want: &[Rect], step: (usize, usize), w: usize, h: usize) -> Vec<Rect> {
    let (gw, gh) = (w.div_ceil(GROUP), h.div_ceil(GROUP));
    let mut on = vec![false; gw * gh];
    for &[x, y, tw, th] in want.iter().filter(|t| t[2] > 0 && t[3] > 0) {
        let (sx, sy) = (step.0 * GROUP, step.1 * GROUP);
        for gy in y / sy..y.saturating_add(th).div_ceil(sy).min(gh) {
            let (a, b) = (x / sx, x.saturating_add(tw).div_ceil(sx).min(gw));
            if a < b {
                on[gy * gw + a..gy * gw + b].fill(true);
            }
        }
    }
    let mut out: Vec<Rect> = vec![];
    for gy in 0..gh {
        let mut gx = 0;
        while gx < gw {
            let run = on[gy * gw + gx..(gy + 1) * gw].iter().take_while(|v| **v).count();
            if run == 0 {
                gx += 1;
                continue;
            }
            match out.iter_mut().find(|r| r[0] == gx && r[2] == run && r[1] + r[3] == gy) {
                Some(r) => r[3] += 1,
                None => out.push([gx, gy, run, 1]),
            }
            gx += run;
        }
    }
    out.iter()
        .map(|&[x, y, tw, th]| {
            let (x, y) = (x * GROUP, y * GROUP);
            [x, y, (tw * GROUP).min(w - x), (th * GROUP).min(h - y)]
        })
        .collect()
}

/// The parts of `rects` inside `block`.
pub(crate) fn inside(rects: &[Rect], block: Rect) -> Vec<Rect> {
    let cut = |r: &Rect| {
        let (x, y) = (r[0].max(block[0]), r[1].max(block[1]));
        let (x1, y1) = ((r[0] + r[2]).min(block[0] + block[2]), (r[1] + r[3]).min(block[1] + block[3]));
        (x < x1 && y < y1).then(|| [x, y, x1 - x, y1 - y])
    };
    rects.iter().filter_map(cut).collect()
}

impl GpuContext {
    /// Path-traced renders trace only these rectangles (`[x, y, w, h]` in pixels, rounded outward to blocks of 8 x 8, with
    /// motion blur up to 32 x 32; parts outside the picture are ignored) until `None` is set. All other pixels keep what
    /// the path tracer's buffers hold.
    pub fn set_tiles(&self, tiles: Option<&[[u32; 4]]>) {
        *self.kiln_tiles.want.borrow_mut() = tiles.map(|t| t.iter().map(|t| t.map(|v| v as usize)).collect());
    }

    /// Call `hook` with every path-traced picture before OIDN, the glare and the view transform (not with the built-in
    /// denoiser, which works in the path tracer's own buffers) until `None` is set.
    pub fn set_raw_hook(&self, hook: Option<RawHook>) {
        *self.kiln_tiles.raw.borrow_mut() = hook;
    }

    pub(crate) fn raw_done(&self, b: &mut jolteon_cpu::postfx::RenderBuffers) {
        if let Some(f) = self.kiln_tiles.raw.borrow_mut().as_mut() {
            f(b);
        }
    }

    pub(crate) fn tiles_on(&self) -> bool {
        self.kiln_tiles.want.borrow().is_some()
    }

    pub(crate) fn tile_step(&self, step: Option<(usize, usize)>) {
        self.kiln_tiles.step.set(step);
    }

    /// What to dispatch of `w` x `h` positions; `None` = all.
    pub(crate) fn tile_cover(&self, w: usize, h: usize) -> Option<Vec<Rect>> {
        let step = self.kiln_tiles.step.get().unwrap_or((1, 1));
        self.kiln_tiles.want.borrow().as_ref().map(|t| cover(t, step, w, h))
    }

    /// The path tracer (`build` of `upload::BUILDS`) that starts at an offset. On Vulkan every one does.
    #[cfg(target_os = "macos")]
    pub(crate) fn pso_tiled(&self, build: usize) -> Result<&ComputePipeline, String> {
        let slot = &self.kiln_tiles.pso[build];
        if slot.get().is_none() {
            let source = super::kiln_mat::build_defines(build)
                + &crate::shader_preamble::generate()
                + &super::kiln_mat::with_offset(super::MSL_SOURCE);
            let p = self.device.new_compute_pipeline(&self.device.new_library_with_source(&source)?, "kernel_pathtrace")?;
            p.based.set(true);
            let _ = slot.set(p);
        }
        Ok(slot.get().expect("just set"))
    }

    /// Have the driver compile the path tracer `build` that `set_tiles` needs, without tracing: its first time can take minutes.
    pub fn warm_tiles(&self, build: usize) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        self.pso_tiled(build)?;
        #[cfg(not(target_os = "macos"))]
        self.pso_path(build)?.handle()?;
        Ok(())
    }

    /// One pass over `rects`. Metal stops a command buffer that runs for seconds, so there they go out in small parts.
    pub(crate) fn trace_tiles(&self, pso: &ComputePipeline, args: &[Arg<'_>], w: usize, h: usize, rects: Vec<Rect>) -> Result<(), String> {
        if SHORT {
            return self.trace_short(pso, args, w, h, &rects);
        }
        const PART: usize = 128;
        let parts: Vec<Vec<Rect>> = if cfg!(target_os = "macos") {
            let split = |r: &Rect| {
                let [x, y, tw, th] = *r;
                (0..th).step_by(PART).flat_map(move |b| (0..tw).step_by(PART).map(move |a| vec![[x + a, y + b, PART.min(tw - a), PART.min(th - b)]]))
            };
            rects.iter().flat_map(split).collect()
        } else {
            vec![rects]
        };
        for part in parts.into_iter().filter(|p| !p.is_empty()) {
            pso.tiles.replace(part);
            let pass: Pass<'_> = (pso, args, w, h);
            let done = self.queue.dispatch_2d_chain_sync(&[pass]);
            pso.tiles.take();
            done?;
        }
        Ok(())
    }

    /// kiln patch w03: the same in short submissions. The samples of a pixel depend only on its place, so the picture stays the
    /// same bit for bit.
    fn trace_short(&self, pso: &ComputePipeline, args: &[Arg<'_>], w: usize, h: usize, rects: &[Rect]) -> Result<(), String> {
        #[cfg(not(target_os = "macos"))]
        pso.handle()?; // the pace is about the GPU, not about compiling
        let (mut count, mut longest) = (0, 0.0f64);
        in_parts(rects, samples(args), None, &mut |blocks| {
            pso.tiles.replace(blocks);
            let start = std::time::Instant::now();
            let done = self.queue.dispatch_2d_args_sync(pso, args, w, h);
            pso.tiles.take();
            let seconds = start.elapsed().as_secs_f64();
            (count, longest) = (count + 1, longest.max(seconds));
            done.map(|()| seconds)
        })?;
        if std::env::var_os("JOLTEON_PROFILE").is_some() {
            eprintln!("kiln path tracer: {count} submissions, longest {:.1} ms", longest * 1e3);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that does 300 million samples of sky in a second and half a million of a breaking wave, as an RTX 3050 Laptop does about,
    /// and waits 8 ms for the last pixels of a submission.
    #[test]
    fn parts_hold_every_pixel_once_and_end_in_time() {
        let (w, h) = (1917, 1079);
        let whole = vec![[0, 0, w, h]];
        let some = vec![[8, 16, 640, 500], [1000, 0, 917, 1079], [0, 600, 8, 8]];
        for (samples, rects, water) in [
            (128.0, &whole, 0..0),
            (128.0, &whole, 400..480),
            (128.0, &whole, 0..h),
            (8.0, &whole, 0..h),
            (4.0, &whole, 1000..h),
            (128.0, &some, 700..710),
            (8.0, &vec![[0, 0, 160, 90]], 30..90),
            (1.0, &vec![[0, 0, 3, 3]], 0..0),
            (8.0, &vec![], 0..0),
        ] {
            for known in [false, true] {
                let cost = |t: &Rect| samples * t[2] as f64 * (t[1]..t[1] + t[3]).map(|y| if water.contains(&y) { 2e-6 } else { 3.3e-9 }).sum::<f64>();
                let work: f64 = rects.iter().map(cost).sum();
                let (mut hit, mut longest, mut n) = (vec![0u8; w * h], 0f64, 0);
                in_parts(rects, samples, known.then_some(work), &mut |blocks| {
                    assert!(!blocks.is_empty());
                    for [x, y, tw, th] in &blocks {
                        assert!(x % 8 == 0 && y % 8 == 0 && x + tw <= w && y + th <= h);
                        (*y..y + th).for_each(|b| hit[b * w + x..b * w + x + tw].iter_mut().for_each(|v| *v += 1));
                    }
                    let seconds = 0.008 + blocks.iter().map(cost).sum::<f64>();
                    (n, longest) = (n + 1, longest.max(seconds));
                    Ok(seconds)
                })
                .expect("run");
                let wanted = |x: usize, y: usize| rects.iter().any(|r| (r[0]..r[0] + r[2]).contains(&x) && (r[1]..r[1] + r[3]).contains(&y));
                assert!(hit.iter().enumerate().all(|(i, &v)| v == u8::from(wanted(i % w, i / w))), "{samples}");
                println!("{samples} samples, {work:.2} s of work: {n} submissions, longest {longest:.3} s");
                assert!(longest < 1.3, "{samples}: {longest} s");
                assert!(f64::from(n) < 9.0 + work / PART_SECONDS * 1.3, "{samples}: {n} submissions for {work} s");
            }
        }
    }

    #[test]
    fn a_chain_goes_out_in_order_and_ends_in_time() {
        let chain = Chain::default();
        // seconds of a pass of 3840 x 2160: a sample is a heavy pass and three light ones; the third picture is forty times as heavy
        for (samples, heavy) in [(64, 0.06), (1, 0.06), (64, 2.4), (64, 0.06), (16, 0.6)] {
            let px = 3840.0 * 2160.0;
            let (at, longest, n, all) = (Cell::new(0), Cell::new(0f64), Cell::new(0), Cell::new(0.0));
            let took = |seconds: f64| {
                (n.set(n.get() + 1), longest.set(longest.get().max(seconds)), all.set(all.get() + seconds));
                seconds
            };
            let passes: Vec<(f64, bool)> = (0..4 * samples).map(|i| (px, i % 4 == 0)).collect();
            let mut whole = |which: std::ops::Range<usize>| {
                assert_eq!(which.start, at.replace(which.end));
                Ok(took(which.map(|i| if i % 4 == 0 { heavy } else { 0.004 }).sum()))
            };
            let mut alone = |i: usize, known: Option<f64>| {
                assert_eq!((i, i % 4), (at.replace(i + 1), 0));
                let mut sum = 0.0;
                in_parts(&[[0, 0, 3840, 2160]], 1.0, known, &mut |blocks| {
                    let seconds = took(heavy * blocks.iter().map(|b| b[2] * b[3]).sum::<usize>() as f64 / px);
                    sum += seconds;
                    Ok(seconds)
                })?;
                Ok(sum)
            };
            chain.run(&passes, &mut whole, &mut alone).expect("run");
            assert_eq!(at.get(), 4 * samples);
            println!("{samples} samples, {:.2} s: {} submissions, longest {:.3} s", all.get(), n.get(), longest.get());
            assert!(!SHORT || longest.get() < 1.0, "{} s", longest.get());
            assert!(f64::from(n.get()) < 6.0 + 2.0 * samples as f64 + 2.0 * all.get() / PART_SECONDS, "{} submissions for {} s", n.get(), all.get());
        }
    }

    #[test]
    fn a_cover_holds_every_wanted_pixel_once() {
        let (w, h) = (480, 270);
        let want = [[3, 5, 40, 20], [30, 10, 60, 9], [470, 262, 30, 30], [0, 100, 1, 1], [600, 0, 9, 9], [9, 9, 0, 4]];
        for step in [(1, 1), (2, 1), (2, 2), (4, 4)] {
            let (gw, gh) = (w / step.0, h / step.1 + usize::from(h % step.1 > 0));
            let mut hit = vec![0u8; gw * gh];
            for [x, y, tw, th] in cover(&want, step, gw, gh) {
                assert!(x % 8 == 0 && y % 8 == 0 && x + tw <= gw && y + th <= gh);
                (y..y + th).for_each(|b| hit[b * gw + x..b * gw + x + tw].iter_mut().for_each(|v| *v += 1));
            }
            assert!(hit.iter().all(|v| *v < 2));
            for [x, y, tw, th] in want {
                for (a, b) in (y..(y + th).min(h)).flat_map(|b| (x..(x + tw).min(w)).map(move |a| (a, b))) {
                    assert_eq!(hit[b / step.1 * gw + a / step.0], 1, "{a},{b} {step:?}");
                }
            }
        }
        assert_eq!(cover(&[[0, 0, w, h]], (1, 1), w, h), [[0, 0, w, h]]);
        assert_eq!(inside(&[[0, 0, 600, 10], [0, 500, 8, 8]], [512, 0, 88, 270]), [[512, 0, 88, 10]]);
    }
}
