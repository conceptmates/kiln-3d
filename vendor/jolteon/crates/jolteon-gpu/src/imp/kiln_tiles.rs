//! kiln patch k143: path-trace only some rectangles of a picture. A pixel's ray, random numbers and place in the
//! output depend only on where it is in the whole picture, so a piece dispatched at its offset gets the very samples it
//! has in the whole picture. The offset is Vulkan's dispatch base (Metal: a constant at buffer 30), which needs a
//! pipeline of its own: made at the first use, so that nobody else waits for it and the whole-picture one stays as it is.

use super::kiln_mat::Pass;
use super::{Arg, ComputePipeline, GpuContext};
use std::cell::{Cell, OnceCell, RefCell};

/// `[x, y, w, h]` in pixels, or in dispatch positions.
type Rect = [usize; 4];

/// Side of a workgroup of the path tracer.
const GROUP: usize = 8;

/// Sees and may change a path-traced picture before it is denoised.
pub type RawHook = Box<dyn FnMut(&mut jolteon_cpu::postfx::RenderBuffers)>;

#[derive(Default)]
pub(crate) struct Tiles {
    /// In pixels; `None` = the whole picture.
    want: RefCell<Option<Vec<Rect>>>,
    /// Pixels per dispatch position, more than one while motion blur takes turns between neighbours (k80).
    step: Cell<Option<(usize, usize)>>,
    /// Gets every raw picture of the path tracer.
    raw: RefCell<Option<RawHook>>,
    /// Without and with `KILN_RICH`.
    pso: [OnceCell<ComputePipeline>; 2],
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

    /// The path tracer (`rich`: with `KILN_RICH`) that starts at an offset.
    pub(crate) fn pso_tiled(&self, rich: bool) -> Result<&ComputePipeline, String> {
        let slot = &self.kiln_tiles.pso[usize::from(rich)];
        if slot.get().is_none() {
            #[cfg(target_os = "macos")]
            let built = {
                let source = if rich { "#define KILN_RICH 1\n" } else { "" }.to_string()
                    + &crate::shader_preamble::generate()
                    + &super::kiln_mat::with_offset(super::MSL_SOURCE);
                let p = self.device.new_compute_pipeline(&self.device.new_library_with_source(&source)?, "kernel_pathtrace")?;
                p.based.set(true);
                p
            };
            #[cfg(not(target_os = "macos"))]
            let built = {
                let p = self.device.new_compute_pipeline(&self.lib, if rich { "kernel_pathtrace_rich" } else { "kernel_pathtrace" })?;
                p.based.set(true);
                p
            };
            let _ = slot.set(built);
        }
        Ok(slot.get().expect("just set"))
    }

    /// Have the driver compile the path tracer that `set_tiles` needs, without tracing: its first time takes minutes.
    pub fn warm_tiles(&self, rich: bool) -> Result<(), String> {
        let _p = self.pso_tiled(rich)?;
        #[cfg(not(target_os = "macos"))]
        _p.handle()?;
        Ok(())
    }

    /// One pass over `rects`. Metal stops a command buffer that runs for seconds, so there they go out in small parts.
    pub(crate) fn trace_tiles(&self, pso: &ComputePipeline, args: &[Arg<'_>], w: usize, h: usize, rects: Vec<Rect>) -> Result<(), String> {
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
