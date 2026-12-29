//! Test pictures for the tuning of a film. The samples of a whole picture, or of some pieces of it, are kept from before the denoiser,
//! put together, and finished as the frames of the film are. And what can be said of a frame before it is drawn.

use super::*;
use jolteon_cpu::postfx::RenderBuffers;
use jolteon_ir::Vec3;
use rayon::prelude::*;
use std::ops::Range;

/// The samples of a picture before the denoiser, of all of it or of some pieces ([`Session::trace_raw`], [`Session::render_raw`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Sum {
    size: [u32; 2],
    spp: u32,
    /// Empty: the whole picture.
    area: Vec<Tile>,
    /// Nothing moved while the shutter was open: albedo and normal are those of the first sample, otherwise means.
    sharp: bool,
    // piece after piece, row after row
    beauty: Vec<Vec3>,
    albedo: Vec<Vec3>,
    normal: Vec<Vec3>,
    alpha: Vec<f32>,
    depth: Vec<f32>,
    /// Of the mean brightness of the samples.
    variance: Vec<f32>,
}

/// What a test picture took, seconds. `wall` holds the other two.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Secs {
    pub wall: f64,
    /// The rays alone, by the clock of the card.
    pub trace: f64,
    pub denoise: f64,
}

/// What is known of a frame before it is drawn ([`Session::ahead`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ahead {
    pub frame: i64,
    /// The longest way of anything in the picture to the next frame, and while the shutter is open, px.
    pub way: f32,
    pub open: f32,
    /// Moments of the open shutter that this way asks for.
    pub poses: u32,
    pub camera_moves: bool,
    pub things_move: bool,
    pub lamps_change: bool,
    /// How far the camera goes to the next frame, over a cut too: units of the scene, degrees.
    pub goes: [f32; 2],
}

/// Where the pixels of `area` lie in a picture `w` px wide: row after row, piece after piece.
fn rows(area: &[Tile], w: u32) -> impl Iterator<Item = Range<usize>> + '_ {
    area.iter().flat_map(move |t| {
        (t.y..t.y + t.h).map(move |y| {
            let at = y as usize * w as usize + t.x as usize;
            at..at + t.w as usize
        })
    })
}

/// Pieces that lie in the picture, side by side.
fn check(area: &[Tile], [w, h]: [u32; 2]) -> Result<()> {
    let to = |a: u32, b: u32| a.saturating_add(b);
    for (i, a) in area.iter().enumerate() {
        if a.w == 0 || a.h == 0 || to(a.x, a.w) > w || to(a.y, a.h) > h {
            return Err(input_err(format!("the piece {a:?} is not in the picture of {w}x{h}")));
        }
        if let Some(b) = area[..i].iter().find(|b| a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h) {
            return Err(input_err(format!("the pieces {b:?} and {a:?} overlap")));
        }
    }
    Ok(())
}

impl Sum {
    fn of(b: &RenderBuffers, spp: u32, area: &[Tile], sharp: bool) -> Sum {
        let whole = Sum {
            size: [b.width, b.height],
            spp,
            area: vec![],
            sharp,
            beauty: vec![],
            albedo: vec![],
            normal: vec![],
            alpha: vec![],
            depth: vec![],
            variance: vec![],
        };
        whole.with(area, [&b.beauty, &b.albedo, &b.normal], [&b.alpha, &b.depth, &b.variance])
    }

    /// `area` out of planes that hold the whole picture; empty = all of them.
    fn with(&self, area: &[Tile], a: [&[Vec3]; 3], b: [&[f32]; 3]) -> Sum {
        fn cut<T: Copy>(v: &[T], area: &[Tile], w: u32) -> Vec<T> {
            if area.is_empty() {
                return v.to_vec();
            }
            let mut out = Vec::with_capacity(area.iter().map(|t| t.w as usize * t.h as usize).sum());
            rows(area, w).for_each(|r| out.extend_from_slice(&v[r]));
            out
        }
        let w = self.size[0];
        let [beauty, albedo, normal] = a.map(|v| cut(v, area, w));
        let [alpha, depth, variance] = b.map(|v| cut(v, area, w));
        Sum { size: self.size, spp: self.spp, area: area.to_vec(), sharp: self.sharp, beauty, albedo, normal, alpha, depth, variance }
    }

    /// The pieces `area` of a whole picture.
    pub fn cut(&self, area: &[Tile]) -> Result<Sum> {
        if !self.area.is_empty() {
            return Err(input_err("only a whole picture can be cut"));
        }
        check(area, self.size)?;
        Ok(self.with(area, [&self.beauty, &self.albedo, &self.normal], [&self.alpha, &self.depth, &self.variance]))
    }

    /// Samples of a pixel.
    pub fn spp(&self) -> u32 {
        self.spp
    }

    /// Of the whole picture, px.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// The pieces it holds; empty = the whole picture.
    pub fn area(&self) -> &[Tile] {
        &self.area
    }

    /// The scale that the denoiser gives a whole picture; it follows from its brightness.
    #[doc(hidden)]
    pub fn denoiser_scale(&self) -> Option<f32> {
        self.area.is_empty().then(|| jolteon_gpu::oidn_scale(&self.beauty, self.size[0] as usize, self.size[1] as usize))
    }

    /// Mean brightness, and the noise in it: the root of the mean variance.
    #[doc(hidden)]
    pub fn light(&self) -> [f64; 2] {
        let n = self.beauty.len().max(1) as f64;
        let light = self.beauty.iter().map(|v| f64::from(luma(*v))).sum::<f64>() / n;
        [light, (self.variance.iter().map(|v| f64::from(*v)).sum::<f64>() / n).sqrt()]
    }

    /// Put the samples of `add` in, where they are: together with what is there, or instead of it. The depth stays.
    fn join(&mut self, add: &[&Sum], with_own: bool) {
        let mut add = add.to_vec();
        add.sort_by_key(|s| s.spp);
        let mut have = vec![if with_own { self.spp } else { 0 }; self.beauty.len()];
        let all = Tile { x: 0, y: 0, w: self.size[0], h: self.size[1] };
        for s in add {
            let area = if s.area.is_empty() { std::slice::from_ref(&all) } else { &s.area[..] };
            for (k, i) in rows(area, self.size[0]).flatten().enumerate() {
                let new = have[i] == 0;
                have[i] += s.spp;
                let share = s.spp as f32 / have[i] as f32;
                let mix = |a: Vec3, b: Vec3| if new { b } else { a + (b - a) * share };
                self.beauty[i] = mix(self.beauty[i], s.beauty[k]);
                self.alpha[i] = if new { s.alpha[k] } else { self.alpha[i] + (s.alpha[k] - self.alpha[i]) * share };
                if !s.sharp {
                    self.albedo[i] = mix(self.albedo[i], s.albedo[k]);
                    self.normal[i] = mix(self.normal[i], s.normal[k]);
                } else if !with_own || s.spp > self.spp {
                    // one sample alone, as in a frame of the film: that of the largest sum, which comes last
                    (self.albedo[i], self.normal[i]) = (s.albedo[k], s.normal[k]);
                }
            }
        }
    }
}

/// Samples of one go of [`Session::along`], and how many a texel gets at most.
const GO: u32 = 32;
const MOST: u32 = 1024;

impl Session {
    /// What comes back along rays into `scene` at a frame of it, from the path tracer: a scene of its own, gone afterwards. After `secs`
    /// seconds no new samples begin.
    pub fn along(&mut self, scene: &kiln_ir::Scene, frame: f64, beams: &kiln_io::game::Beams, assets: &mut Assets, secs: f64) -> Result<kiln_io::game::Seen> {
        let n = beams.n;
        // of the picture, right and up are x and z, and into it goes y; its table begins at the bottom
        let entry = |[o, d]: [[f32; 3]; 2]| {
            let on = if d == [0.0; 3] { 0.0 } else { 1.0 };
            [[o[0], o[2], o[1], 1.0], [d[0], d[2], d[1], on]]
        };
        let rays = beams.rays.chunks(n + 1).rev().flatten().map(|r| entry(*r)).collect();
        let mut src = IrSource::new(scene, assets, &IrOptions { levels: false, ..Default::default() })?;
        src.look_along(rays);
        let shot = self.upload(Src::Ir(Box::new(src)))?;
        let (was, eye) = (self.active, self.camera_override);
        let shot = self.push_shot(shot);
        let r = self.gather(frame, n as u32, secs);
        self.camera_override = eye;
        self.unload(shot)?;
        if let Some(i) = was {
            self.set_active(i);
        }
        r
    }

    fn gather(&mut self, frame: f64, n: u32, secs: f64) -> Result<kiln_io::game::Seen> {
        let t0 = Instant::now();
        self.set_time(frame / self.timeline()?.fps.max(1e-6))?;
        self.set_camera_override(Some(Camera {
            pos: Vec3::ZERO,
            target: Vec3::Y,
            up: Vec3::Z,
            // the rays begin close before what they are to see
            z_near: 0.0,
            projection: jolteon_ir::CameraProjection::Rays { size: [n + 1; 2] },
            ..Camera::default()
        }));
        let req = RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(n, n, GO) };
        let mut sum = vec![(Vec3::ZERO, 0.0f32); (n * n) as usize];
        let mut goes = 0;
        while goes < 2 || (goes * GO < MOST && t0.elapsed().as_secs_f64() < secs) {
            let (new, _) = self.trace_raw(&req, grain(f64::from(goes)), &[])?;
            sum.par_iter_mut().zip(new.beauty.par_iter().zip(&new.variance)).for_each(|(s, (c, v))| *s = (s.0 + *c, s.1 + *v));
            goes += 1;
        }
        let k = 1.0 / goes as f32;
        let px = sum.into_iter().map(|(c, v)| ((c * k).to_array(), v * k * k)).collect();
        let scene = &self.shot(self.active_index()?)?.scene;
        let (c, lut) = (req.config(scene), scene.kiln_lut.clone());
        let show = move |c: [f32; 3], cfg: &RenderConfig| {
            let c = Vec3::new(c[0], c[1], c[2]) * cfg.exposure_ev.exp2();
            let c = match cfg.kiln_look.filter(|_| cfg.tonemap == ToneMapper::Agx) {
                Some(look) => jolteon_cpu::agx_exact::agx(c, Some(look)),
                None => jolteon_cpu::postfx::apply_tonemap(c, cfg.tonemap),
            };
            let c = [c.x, c.y, c.z].map(jolteon_ir::math::linear_to_srgb);
            lut.as_ref().map_or(c, |l| l.at(c)).map(|v| v.clamp(0.0, 1.0))
        };
        Ok(kiln_io::game::Seen { px, show: Box::new(move |v| show(v, &c)) })
    }
}

/// A number that looks like chance, another one for every `n` (splitmix64).
fn scattered(n: u64) -> u64 {
    let n = n.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let n = (n ^ (n >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let n = (n ^ (n >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    n ^ (n >> 31)
}

/// The random numbers of the picture at frame `at`, between two frames too. The last bit belongs to test pictures.
fn grain(at: f64) -> u32 {
    let part = ((at - at.floor()) * 1024.0) as u64;
    (scattered(at.floor() as i64 as u64 ^ (part << 40)) >> 33) as u32
}

fn luma(v: Vec3) -> f32 {
    0.2126 * v.x + 0.7152 * v.y + 0.0722 * v.z
}

/// Brightness as the eye takes it, on a scale where 1 is white, and how much of a small difference is left there; `k` = exposure.
fn shown(v: f32, k: f32) -> [f32; 2] {
    let x = (v * k).max(0.0) + 0.18;
    if x.is_finite() { [1.0 - 0.18 / x, k * 0.18 / (x * x)] } else { [1.0, 0.0] }
}

/// How much of the noise of a pixel one sees.
fn seen(v: Vec3, variance: f32, k: f32) -> f32 {
    let n = variance.max(0.0).sqrt() * shown(luma(v), k)[1];
    if n.is_finite() { n } else { 0.0 }
}

/// Means of `f(pixel)` over every whole square of `side` px, row by row.
fn squares(size: [u32; 2], side: u32, f: impl Fn(usize) -> f32 + Sync) -> Vec<f32> {
    let side = side.max(1) as usize;
    let [w, h] = size.map(|v| v as usize);
    let (across, down) = (w / side, h / side);
    let one = |i: usize| {
        let (x, y) = (i % across * side, i / across * side);
        let px = (y..y + side).flat_map(|y| y * w + x..y * w + x + side);
        px.map(&f).sum::<f32>() / (side * side) as f32
    };
    (0..across * down).into_par_iter().map(one).collect()
}

/// The noise one would see in one of twenty blocks of a tiny picture; `None` = black nearly everywhere.
fn worst(b: &RenderBuffers, k: f32) -> Option<f32> {
    const BLACK: f32 = 0.02;
    let (size, side) = ([b.width, b.height], 4);
    let bright = squares(size, side, |i| shown(luma(b.beauty[i]), k)[0]);
    if bright.iter().filter(|v| **v < BLACK).count() as f32 >= 0.97 * bright.len() as f32 {
        return None;
    }
    let mut noise = squares(size, side, |i| seen(b.beauty[i], b.variance[i], k));
    noise.sort_by(f32::total_cmp);
    noise.get((noise.len() * 19 / 20).min(noise.len().saturating_sub(1))).copied()
}

impl Session {
    /// Why no test pictures can be made of this film.
    fn no_trial(&self, req: &RenderRequest) -> Option<&'static str> {
        let i = self.active_index().ok();
        if req.mode != Mode::Pt || req.audit {
            return Some("only pt pictures without an audit");
        }
        match req.denoise {
            kiln_ir::Denoise::Off => None,
            kiln_ir::Denoise::Oidn if self.ctx.oidn_device().is_some() => None,
            _ => Some("Kiln's own denoiser keeps the samples to itself"),
        }
        .or(i.is_some_and(|i| !self.wanted_layers(i).is_empty()).then_some("layers are pictures of their own"))
        .or(i.and_then(|i| self.shots[i].as_ref()).is_some_and(|s| self.camera_override.is_none() && s.two_eyes()).then_some("a stereo camera draws two pictures"))
    }

    fn may_try(&self, req: &RenderRequest) -> Result<usize> {
        req.validate()?;
        match self.no_trial(req) {
            Some(why) => Err(input_err(format!("test picture: {why}"))),
            None => self.active_index(),
        }
    }

    /// `f` with nothing in the picture but what the rays bring: no compositor, no layers, no glare, no passes.
    fn bare<T>(&mut self, i: usize, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let (seed, passes) = (self.pt_seed, std::mem::replace(&mut self.passes_on, false));
        let glare = self.shot_mut(i)?.scene.glare.take();
        self.lay.making = true;
        let r = f(self);
        self.lay.making = false;
        (self.pt_seed, self.passes_on) = (seed, passes);
        self.shot_mut(i)?.scene.glare = glare;
        r
    }

    /// The scene as it stands, drawn in one go; `keep` sees the samples before the denoiser and may change them.
    fn raw_one<T: 'static>(&mut self, i: usize, req: &RenderRequest, mut keep: impl FnMut(&mut RenderBuffers) -> T + 'static) -> Result<(Frame, T)> {
        self.first_frame(i)?;
        self.shots[i].iter_mut().try_for_each(|s| s.first_pose(&self.ctx))?;
        // also under `bare`: the light of the room that a `fast` picture left is no light of the film
        self.light_room(i, req)?;
        let own = self.shot(i)?.scene.camera;
        let got = Rc::new(RefCell::new(None));
        let to = got.clone();
        self.ctx.set_raw_hook(Some(Box::new(move |b| *to.borrow_mut() = Some(keep(b)))));
        let r = self.render_one(req);
        self.ctx.set_raw_hook(None);
        if r.is_err() {
            self.shot_mut(i)?.scene.camera = own; // it may have stopped while another camera stood in
        }
        let f = r?;
        let got = got.take();
        Ok((f, got.ok_or_else(|| gpu_err("no raw picture"))?))
    }

    /// `f` and what it took; the stages of [`Session::take_stages`] count on.
    fn timed<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<(T, Secs)> {
        let before = self.ctx.take_stages();
        let (t, wait) = (Instant::now(), prepared_secs());
        let r = f(self);
        // the driver may have compiled a program for it: no part of what a picture takes
        let wall = (ms(t) - 1e3 * (prepared_secs() - wait)).max(0.0);
        let now = self.ctx.take_stages();
        let sum = |names: &[&str]| now.iter().filter(|s| names.contains(&s.0)).map(|s| s.1).sum::<f64>();
        let mut trace = sum(&["gpu_all"]) - sum(&["gpu_update", "gpu_deform", "gpu_blas", "gpu_tlas"]);
        if trace <= 0.0 {
            trace = sum(&["trace", "trace_rest"]);
        }
        before.into_iter().chain(now.iter().copied()).for_each(|(n, v)| self.ctx.stage(n, v));
        let denoise = self.ctx.last_denoise().1.min(wall);
        Ok((r?, Secs { wall: wall / 1e3, trace: trace.clamp(0.0, wall - denoise) / 1e3, denoise: denoise / 1e3 }))
    }

    /// Trace the active shot as it stands, with `req.spp` samples and the random numbers of `seed`, and keep the samples: nothing is
    /// denoised or shown. Only the pieces `area`, which must not overlap; empty = the whole picture. A piece gets the very samples it
    /// has in the whole picture.
    ///
    /// ```no_run
    /// # fn f(s: &mut kiln_render::Session) -> kiln_render::Result<()> {
    /// use kiln_render::{RenderRequest, Tile};
    /// let req = |spp| RenderRequest::pt(1920, 1080, spp);
    /// let piece = [Tile { x: 640, y: 320, w: 384, h: 384 }];
    /// s.set_frame(12)?;
    /// let (ground, _) = s.trace_raw(&req(8), 1, &[])?;
    /// let (more, took) = s.trace_raw(&req(24), 2, &piece)?;
    /// // the whole picture has 8 samples, the piece 32
    /// let (frame, _) = s.finish_raw(&req(32), &ground, &[&more], true)?;
    /// println!("{:.2} s for {} bytes", took.wall, frame.rgba.len());
    /// # Ok(())
    /// # }
    /// ```
    pub fn trace_raw(&mut self, req: &RenderRequest, seed: u32, area: &[Tile]) -> Result<(Sum, Secs)> {
        let i = self.may_try(req)?;
        check(area, [req.width, req.height])?;
        let req = RenderRequest { denoise: kiln_ir::Denoise::Off, ..*req };
        let (spp, own) = (req.spp, area.to_vec());
        let tiles: Vec<[u32; 4]> = area.iter().map(|t| [t.x, t.y, t.w, t.h]).collect();
        self.ctx.set_tiles(Some(&tiles[..]).filter(|t| !t.is_empty()));
        let r = self.timed(|s| {
            s.bare(i, |s| {
                s.pt_seed = seed;
                s.raw_one(i, &req, move |b| Sum::of(b, spp, &own, false))
            })
        });
        self.ctx.set_tiles(None);
        let ((_, mut sum), took) = r?;
        sum.sharp = self.last_motion.is_none();
        Ok((sum, took))
    }

    /// The picture that [`Session::render`] makes, traced in full (also under [`Session::set_still`]), and its samples.
    pub fn render_raw(&mut self, req: &RenderRequest) -> Result<(Frame, Sum, Secs)> {
        let i = self.may_try(req)?;
        let spp = req.spp;
        let ((f, mut sum), took) = self.timed(|s| s.raw_one(i, req, move |b| Sum::of(b, spp, &[], false)))?;
        sum.sharp = self.last_motion.is_none();
        Ok((f, sum, took))
    }

    /// Finish the whole picture `ground` as a frame of the film: denoiser, compositor, glare and view of the scene as it stands. The
    /// samples of `add` count where they are, together with those of the ground or, without `with_ground`, instead of them.
    /// See [`Session::trace_raw`].
    pub fn finish_raw(&mut self, req: &RenderRequest, ground: &Sum, add: &[&Sum], with_ground: bool) -> Result<(Frame, Secs)> {
        let i = self.may_try(req)?;
        let size = [req.width, req.height];
        if ground.size != size || !ground.area.is_empty() || add.iter().any(|s| s.size != size) {
            return Err(input_err(format!("test picture: the samples are not those of a picture of {}x{}", size[0], size[1])));
        }
        let mut whole = ground.clone();
        whole.join(add, with_ground);
        let mut whole = Some(whole);
        // no rays, and no moments of the shutter: both are in the samples
        self.ctx.set_tiles(Some(&[]));
        let shutter = self.shutter.replace(0.0);
        let r = self.timed(|s| {
            s.raw_one(i, req, move |b| {
                if let Some(w) = whole.take() {
                    (b.beauty, b.albedo, b.normal, b.alpha, b.depth) = (w.beauty, w.albedo, w.normal, w.alpha, w.depth);
                }
            })
        });
        self.shutter = shutter;
        self.ctx.set_tiles(None);
        r.map(|((f, ()), took)| (f, took))
    }

    /// A tiny quick picture of the frame that stands: how much noise one would see in it without a denoiser, in the worst twentieth
    /// of the picture. `None` = it is black nearly everywhere.
    pub fn scout(&mut self, req: &RenderRequest) -> Result<Option<f32>> {
        let i = self.may_try(req)?;
        let k = req.config(&self.shot(i)?.scene).exposure_ev.exp2();
        let [w, h] = Tiny::size(Grid { w: req.width, h: req.height });
        let small = RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(w, h, still::TINY_SPP) };
        self.bare(i, |s| {
            s.pt_seed = RenderConfig::default().seed; // not that of the last picture
            s.tiny = true;
            let r = s.raw_one(i, &small, move |b| worst(b, k));
            s.tiny = false;
            r.map(|r| r.1)
        })
    }

    /// Two maps of the whole picture `sum`, a number for every whole square of `side` px, row by row: how much fine detail there is
    /// in focus; how far the fastest thing goes while the shutter is open, px.
    pub fn map(&mut self, req: &RenderRequest, sum: &Sum, side: u32) -> Result<[Vec<f32>; 2]> {
        let i = self.may_try(req)?;
        let (size, eye, shutter) = ([req.width, req.height], self.camera_override, self.shutter);
        if sum.size != size || !sum.area.is_empty() || side == 0 {
            return Err(input_err("test picture: a map needs the samples of a whole picture"));
        }
        self.first_frame(i)?;
        let sh = self.shot_mut(i)?;
        let cam = eye.unwrap_or(sh.scene.camera);
        let spread = cam.aperture_radius() * size[1] as f32 / (cam.fov_y_deg.to_radians() * 0.5).tan().max(1e-3) * 0.5;
        let [w, h] = size.map(|v| v as usize);
        let fine = squares(size, side, |p| {
            let (x, y) = (p % w, p / w);
            let near = [[p - usize::from(x > 0), p + usize::from(x + 1 < w)], [p - if y > 0 { w } else { 0 }, p + if y + 1 < h { w } else { 0 }]];
            let bend = |[a, b]: [usize; 2]| {
                let (c, n) = (&sum.albedo, &sum.normal);
                luma(c[p] * 2.0 - c[a] - c[b]).abs() + 0.5 * (n[p] * 2.0 - n[a] - n[b]).len()
            };
            // out of focus each pixel shows one point of a blurred disc: that is no detail
            let soft = spread * (1.0 / sum.depth[p].max(1e-3) - 1.0 / cam.focus_distance.max(1e-3)).abs();
            let v = near.into_iter().map(bend).sum::<f32>() / (1.0 + soft * soft);
            if v.is_finite() { v } else { 0.0 }
        });
        let way = sh.ways(size, side, eye, shutter);
        Ok([fine, way])
    }

    /// Which grain the next pictures have. `None`: the one that every picture has. A frame of a film, or a moment between two:
    /// its own where the camera moves, so that the eye takes the mean of a few frames; where it stands the grain stands too, like
    /// that of a picture alone. `goes`: a bone or a constraint leads the camera and it moves here. A scene that is posed for one
    /// frame hides that.
    pub fn set_grain(&mut self, frame: Option<f64>, goes: bool) -> Result<()> {
        self.pt_seed = RenderConfig::default().seed;
        let Some(at) = frame.filter(|_| self.camera_override.is_none()) else { return Ok(()) };
        let i = self.active_index()?;
        let sh = self.shot_mut(i)?;
        let (fps, own) = (sh.info.timeline.fps.max(1e-6), sh.scene.camera);
        let [a, b, c] = [at - 1.0, at, at + 1.0].map(|f| sh.state(f / fps, f / fps).camera.unwrap_or(own));
        // on both sides: a frame that shows the same as its neighbour has the neighbour's grain
        if goes || !motion::same_camera(&a, &b) && !motion::same_camera(&b, &c) {
            self.pt_seed = grain(at);
        }
        Ok(())
    }

    /// What can be said of `frames` without drawing them, a row for each: how far things go, how many moments of the shutter that
    /// takes, and what changes to the next frame. The scene stays as it stands.
    pub fn ahead(&mut self, frames: &[i64], req: &RenderRequest) -> Result<Vec<Ahead>> {
        let i = self.active_index()?;
        self.first_frame(i)?;
        let (eye, shutter) = (self.camera_override, self.shutter);
        let sh = self.shot_mut(i)?;
        let stand: Vec<bool> = sh.scene.objects.iter().map(|o| o.visible).collect();
        let mut out: Vec<Ahead> = Vec::with_capacity(frames.len());
        let (mut next, mut bad) = (None, None);
        for f in frames {
            match sh.row(*f, next.take(), [req.width, req.height], eye, shutter, out.last()) {
                Ok((row, d)) => {
                    out.push(row);
                    next = Some((f + 1, d));
                }
                Err(e) => {
                    bad = Some(e);
                    break;
                }
            }
        }
        sh.scene.objects.iter_mut().zip(stand).for_each(|(o, v)| o.visible = v);
        bad.map_or(Ok(out), Err)
    }
}

impl Shot {
    fn state(&mut self, centre: f64, t: f64) -> FrameDeltas {
        let mut d = FrameDeltas::default();
        self.at(centre, t, &mut d);
        d
    }

    fn two_eyes(&self) -> bool {
        let tl = &self.info.timeline;
        matches!(&self.source, Src::Ir(s) if s.stereo(self.time.unwrap_or_else(|| tl.time_of(tl.start))).is_some())
    }

    /// Frames the shutter is open.
    fn open(&self, shutter: Option<f64>) -> f64 {
        shutter.unwrap_or_else(|| self.source.get().shutter()).max(0.0)
    }

    fn camera_at(&self, t: f64) -> Option<kiln_ir::Id> {
        match &self.source {
            Src::Ir(s) => s.camera_at(t),
            Src::Dyn(_) => None,
        }
    }

    /// Frame `f`, and the state of the frame after it. `here`: the state of a frame if it is known; `before`: the row of the last one.
    fn row(
        &mut self,
        f: i64,
        here: Option<(i64, FrameDeltas)>,
        size: [u32; 2],
        eye: Option<Camera>,
        shutter: Option<f64>,
        before: Option<&Ahead>,
    ) -> Result<(Ahead, FrameDeltas)> {
        /// A longer way, and so many times that of the frame before, may be a jump.
        const JUMP: [f32; 2] = [8.0, 3.0];
        let tl = self.info.timeline;
        let (t, u) = (tl.time_of(f), tl.time_of(f + 1));
        let here = here.filter(|h| h.0 == f).map_or_else(|| self.state(t, t), |h| h.1);
        let next = self.state(u, u);
        for (o, v) in here.visibility.iter().chain(next.visibility.iter().filter(|n| n.1)) {
            if let Some(o) = self.scene.objects.get_mut(*o as usize) {
                o.visible = *v;
            }
        }
        let mut paths = crate::particles::paths(self.source.clouds(), 0.5 * (t + u), u - t, 1024)?;
        paths.extend(crate::liquid::paths(self.source.liquid(), f as f64, u - t, 1024).map_err(input_err)?);
        if !self.source.seas().is_empty() {
            let (eye, aspect) = (eye.or(here.camera).unwrap_or(self.scene.camera), size[0] as f32 / size[1].max(1) as f32);
            paths.extend(crate::water::paths(self.source.seas(), 0.5 * (t + u), u - t, &eye, aspect));
        }
        let cam = eye.unwrap_or(self.scene.camera);
        let way = |s: &Self, to: &FrameDeltas| {
            let spec = &s.source.get().snapshot().deform;
            motion::screen_motion(&s.scene, spec, &cam, eye.is_some(), [&here, &here, to], &paths, size[0], size[1])
        };
        // the shutter sees no cut and nothing that a held key puts elsewhere: there what it sees is asked for again
        let mut held = (self.camera_at(t) != self.camera_at(u)).then(|| self.state(t, u));
        let mut px = way(self, held.as_ref().unwrap_or(&next));
        if held.is_none() && px[0] > JUMP[0] && px[0] > JUMP[1] * before.map_or(0.0, |b| b.way) {
            let d = self.state(t, u);
            px = way(self, &d);
            held = Some(d);
        }
        let to = held.as_ref().unwrap_or(&next);
        let open = self.open(shutter) as f32;
        let fog = !self.scene.kiln_fog.bodies.is_empty() || !self.source.gas().is_empty() || self.scene.kiln_splats;
        let lit = here.lights != to.lights || here.materials != to.materials || here.visibility != to.visibility;
        let still = open <= 0.0 || paths.is_empty() && !lit && !motion::differs(&here, to, eye.is_none());
        let poses = if still {
            1
        } else {
            let (inside, beside) = (px[0] * open, (px[1] * open).min(motion::USUAL_POSES as f32));
            let n = motion::poses_for(inside).max(motion::poses_for(beside));
            motion::fewer_poses(n, inside.max(beside)).max(if lit || fog { motion::USUAL_POSES } else { 1 })
        };
        let camera = |d: &FrameDeltas| eye.or(d.camera).unwrap_or(cam);
        let (a, b, c) = (camera(&here), camera(&next), camera(to));
        let turn = (0.5 * (b.basis().2 - a.basis().2).len()).min(1.0).asin() * 2.0;
        let same = here.transforms == next.transforms && here.joint_rows == next.joint_rows && here.morph_weights == next.morph_weights;
        let row = Ahead {
            frame: f,
            way: px[0],
            open: px[0] * open,
            poses,
            camera_moves: !motion::same_camera(&a, &c),
            things_move: !same
                || here.visibility != next.visibility
                || here.materials != next.materials
                || !paths.is_empty()
                || !self.source.gas().is_empty()
                || !self.source.liquid().is_empty(),
            lamps_change: here.lights != next.lights,
            goes: [(b.pos - a.pos).len(), turn.to_degrees()],
        };
        Ok((row, next))
    }

    /// How far the fastest thing in each square of `side` px goes while the shutter is open (at least a tenth of a frame). What fills
    /// half the picture does not count: a floor or a sky is not the thing one looks at.
    fn ways(&mut self, size: [u32; 2], side: u32, eye: Option<Camera>, shutter: Option<f64>) -> Vec<f32> {
        let tl = self.info.timeline;
        let t = self.time.unwrap_or_else(|| tl.time_of(tl.start));
        let half = 0.5 * self.open(shutter).max(0.1) / tl.fps.max(1e-6);
        let [w, h] = size.map(|v| v as f32);
        let [a, b] = [t - half, t + half].map(|u| {
            let d = self.state(t, u);
            let cam = eye.or(d.camera).unwrap_or(self.scene.camera);
            motion::things(&self.scene, &self.source.get().snapshot().deform, &cam, &[d], size[0], size[1])
        });
        let (across, down) = ((size[0] / side) as usize, (size[1] / side) as usize);
        let mut way = vec![0.0f32; across * down];
        if way.is_empty() {
            return way;
        }
        for (a, b) in a.iter().zip(&b) {
            let (Some(a), Some(b)) = (a.rect, b.rect) else { continue };
            let inside = |r: [f32; 4]| [r[0].clamp(0.0, w), r[1].clamp(0.0, h), r[2].clamp(0.0, w), r[3].clamp(0.0, h)];
            let part = |r: [f32; 4]| (r[2] - r[0]) * (r[3] - r[1]) / (w * h);
            let go = |k: usize| (b[k] - a[k]).abs().max((b[k + 2] - a[k + 2]).abs());
            let (far, a, b) = (go(0).hypot(go(1)), inside(a), inside(b));
            if !far.is_finite() || part(a).max(part(b)) > 0.5 || part(a).max(part(b)) <= 0.0 {
                continue;
            }
            let at = |v: f32, most: usize| ((v / side as f32) as usize).min(most);
            for y in at(a[1].min(b[1]), down)..at(a[3].max(b[3]), down - 1) + 1 {
                for x in at(a[0].min(b[0]), across)..at(a[2].max(b[2]), across - 1) + 1 {
                    way[y * across + x] = way[y * across + x].max(far);
                }
            }
        }
        way
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(v: f32, spp: u32, area: &[Tile], sharp: bool) -> Sum {
        let mut b = RenderBuffers::new(40, 20, 0);
        for c in [&mut b.beauty, &mut b.albedo, &mut b.normal] {
            c.fill(Vec3::new(v, v, v));
        }
        b.alpha.fill(v);
        b.depth.fill(v);
        b.variance.fill(v);
        Sum::of(&b, spp, area, sharp)
    }

    #[test]
    fn samples_are_put_together_by_their_number() {
        let area = [Tile { x: 0, y: 0, w: 8, h: 8 }, Tile { x: 32, y: 12, w: 8, h: 8 }];
        let whole = flat(1.0, 8, &[], false);
        assert_eq!((whole.beauty.len(), whole.cut(&area).unwrap().beauty.len()), (800, 128));
        assert!(whole.cut(&area).unwrap().cut(&area).is_err());
        for sharp in [false, true] {
            let ground = Sum { sharp, ..whole.clone() };
            let (a, b) = (flat(4.0, 16, &area, sharp), flat(10.0, 40, &area, sharp));
            let mut s = ground.clone();
            s.join(&[&b, &a], true);
            // 8 of 1, 16 of 4, 40 of 10; without blur the guides are those of the 40
            let (mean, guide) = ((8.0 + 64.0 + 400.0) / 64.0, if sharp { 10.0 } else { 7.375 });
            for (i, inside) in [(0, true), (7 + 7 * 40, true), (8, false), (799, true), (31 + 19 * 40, false)] {
                let want = |v: f32| if inside { v } else { 1.0 };
                assert!((s.beauty[i].x - want(mean)).abs() < 1e-5 && (s.alpha[i] - want(mean)).abs() < 1e-5, "{i} {:?}", s.beauty[i]);
                assert!((s.albedo[i].y - want(guide)).abs() < 1e-5 && (s.normal[i].z - want(guide)).abs() < 1e-5, "{i} {:?}", s.albedo[i]);
                assert_eq!(s.depth[i], 1.0);
            }
            let mut s = ground.clone();
            s.join(&[&a], false);
            assert_eq!([s.beauty[0].x, s.albedo[0].x, s.beauty[8].x], [4.0, 4.0, 1.0]);
            // fewer samples than the ground has: its guides stay
            let mut s = ground.clone();
            s.join(&[&flat(4.0, 4, &area, sharp)], true);
            assert_eq!([s.beauty[0].x, s.albedo[0].x], if sharp { [2.0, 1.0] } else { [2.0, 2.0] });
            let mut s = ground.clone();
            s.join(&[], true);
            assert_eq!(s, ground);
        }
    }

    #[test]
    fn each_moment_of_a_film_has_its_own_grain() {
        // whole frames keep the numbers they always had
        for f in [-3i64, 0, 1, 10, 300] {
            assert_eq!(grain(f as f64), (scattered(f as u64) >> 33) as u32);
        }
        // at a quarter of the speed
        let mut all: Vec<u32> = (0..40).map(|i| grain(f64::from(i) / 4.0)).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 40);
    }

    #[test]
    fn pieces_lie_in_the_picture_side_by_side() {
        let t = |x, y, w, h| Tile { x, y, w, h };
        assert!(check(&[t(0, 0, 32, 32), t(32, 0, 32, 32), t(0, 32, 64, 32)], [64, 64]).is_ok());
        for bad in [vec![t(33, 0, 32, 32)], vec![t(0, 0, 0, 5)], vec![t(u32::MAX, 0, 2, 2)], vec![t(0, 0, 32, 32), t(31, 31, 8, 8)]] {
            assert!(check(&bad, [64, 64]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_scout_sees_noise_and_black() {
        let mut b = RenderBuffers::new(80, 40, 0);
        assert_eq!(worst(&b, 1.0), None);
        // a bright corner of a tenth of the picture has the noise
        for (x, y) in (0..16).flat_map(|y| (0..20).map(move |x| (x, y))) {
            b.beauty[y * 80 + x] = Vec3::new(0.18, 0.18, 0.18);
            b.variance[y * 80 + x] = 0.01;
        }
        let v = worst(&b, 1.0).unwrap();
        assert!((v - 0.1 * 0.18 / (0.36 * 0.36)).abs() < 1e-3, "{v}");
        assert!(worst(&b, 1.0 / 64.0).is_none(), "exposed to black");
        b.beauty[0] = Vec3::new(f32::INFINITY, 0.0, 0.0);
        b.variance[1] = f32::NAN;
        assert!(worst(&b, 1.0).unwrap().is_finite());
        assert_eq!(squares([70, 40], 32, |i| (i % 70 / 32) as f32), [0.0, 1.0]);
    }
}
