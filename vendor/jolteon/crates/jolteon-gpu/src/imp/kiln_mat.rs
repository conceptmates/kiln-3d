//! kiln patch m02: Kiln material graphs on the GPU. The programs, one table of per-instance data and the rest positions
//! of deforming meshes ride after the per-triangle material ids (`tri_mats`), a buffer every kernel already binds; a
//! material points at its program with `shader_range = [word, 1 << 31]`. Only the `*_mat` kernels read any of it.
use super::kiln_tiles::{in_parts, samples, SHORT};
use super::{Arg, Buffer, ComputePipeline, GpuContext};
use crate::upload::{GpuMaterial, InstancedScenePlan};
use jolteon_ir::Scene;
use std::cell::RefCell;
use std::rc::Rc;

/// Where the graph data of an uploaded scene is.
#[derive(Default)]
pub struct MatSlots {
    /// (material, absolute word of its program).
    programs: Vec<(usize, u32)>,
    /// (absolute word, true = seconds / false = frame).
    time: Vec<(usize, bool)>,
    last: Option<(f32, f32)>,
}

/// Whether any material carries a graph (then the `*_mat` kernels draw the scene).
pub fn has_graphs(scene: &Scene) -> bool {
    scene.materials.iter().any(|m| m.kiln_graph.is_some())
}

/// Seconds one submission of graph work should take: far below the watchdogs of Metal and the NVIDIA driver, and other
/// programs get the GPU in between.
const SUBMIT_SECONDS: f64 = 0.05;
/// Work units (`KilnGraph::load`, an upper bound) of the first submission, the most one may ever hold, and the most one
/// dispatch in it may hold: a GPU can turn to another program between two dispatches.
const SUBMIT_FIRST: f64 = 5.0e7;
const SUBMIT_MOST: f64 = 1.0e10;
const DISPATCH_MOST: f64 = 1.0e9;

type Tile = [usize; 4];

/// How much graph work this GPU does: the slowest submission so far sets the size of the next. A tile of sky says nothing
/// about a tile full of noise, so the size only doubles from one to the next.
pub(crate) struct Pace {
    /// Units per second of the slowest submission, units of the next one.
    slowest: std::cell::Cell<f64>,
    units: std::cell::Cell<f64>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { slowest: std::cell::Cell::new(f64::INFINITY), units: std::cell::Cell::new(SUBMIT_FIRST) }
    }
}

impl Pace {
    fn done(&self, units: f64, seconds: f64) {
        // A short one is mostly the cost of submitting, or sky, and says nothing about the next. What was slow wears off:
        // it may have been another program's turn, and a few submissions of sky must not forget the heavy part.
        let rate = if seconds > SUBMIT_SECONDS * 0.1 { units / seconds } else { f64::INFINITY };
        self.slowest.set((self.slowest.get() * 1.1).min(rate));
        self.units.set((self.units.get() * 2.0).min(self.slowest.get() * SUBMIT_SECONDS).clamp(SUBMIT_FIRST * 0.1, SUBMIT_MOST));
    }

    /// The tile `[x, y, w, h]` of about `px` pixels after the pixels before (`x`, `y`): whole rows of 8 x 8 blocks, or
    /// part of one.
    fn tile(px: f64, w: usize, h: usize, x: usize, y: usize) -> Tile {
        let rows = (px / w as f64 / 8.0).min(1e6) as usize * 8;
        if x == 0 && rows >= 8 {
            return [0, y, w, rows.min(h - y)];
        }
        let cols = ((px / 64.0).min(1e6) as usize * 8).max(8);
        [x, y, cols.min(w - x), 8.min(h - y)]
    }

    /// Submit a chain of passes (`load` in units per pixel, `w`, `h`): `submit(first pass, passes, tiles)`. Passes
    /// without graphs share a submission, whole (no tiles); a pass with graphs goes out alone, in tiles.
    pub(crate) fn run(
        &self,
        passes: &[(f64, usize, usize)],
        submit: &mut dyn FnMut(usize, usize, Vec<Tile>) -> Result<(), String>,
    ) -> Result<(), String> {
        let (mut count, mut longest) = (0, 0.0f64);
        self.run_clocked(passes, &mut |at, n, tiles| {
            let graph = !tiles.is_empty();
            let start = std::time::Instant::now();
            submit(at, n, tiles)?;
            let seconds = start.elapsed().as_secs_f64();
            if graph {
                (count, longest) = (count + 1, longest.max(seconds));
            }
            Ok(seconds)
        })?;
        if std::env::var_os("JOLTEON_PROFILE").is_some() {
            eprintln!("kiln graphs: {count} submissions, longest {:.1} ms", longest * 1e3);
        }
        Ok(())
    }

    /// `run`, with `submit` telling how many seconds it took.
    fn run_clocked(
        &self,
        passes: &[(f64, usize, usize)],
        submit: &mut dyn FnMut(usize, usize, Vec<Tile>) -> Result<f64, String>,
    ) -> Result<(), String> {
        let mut i = 0;
        while i < passes.len() {
            let (load, w, h) = passes[i];
            let plain = passes[i..].iter().take_while(|p| p.0 <= 0.0).count();
            if plain > 0 {
                submit(i, plain, vec![])?;
                i += plain;
                continue;
            }
            let (mut x, mut y) = (0, 0);
            while w > 0 && y < h {
                let most = self.units.get();
                let (mut tiles, mut units) = (vec![], 0.0);
                while y < h && (tiles.is_empty() || units < 0.9 * most) {
                    let t = Self::tile((most - units).min(DISPATCH_MOST) / load, w, h, x, y);
                    units += load * (t[2] * t[3]) as f64;
                    tiles.push(t);
                    x += t[2];
                    if x >= w {
                        (x, y) = (0, y + t[3]);
                    }
                }
                self.done(units, submit(i, 1, tiles)?);
            }
            i += 1;
        }
        Ok(())
    }
}

/// Work per pixel, at most, when a pixel shades `points` points and tests `holes` cut-outs; 0 = no graph. Never less
/// than 1 with a graph in the scene, so that its passes stay in tiles.
pub(crate) fn load(scene: &Scene, points: u32, holes: u32) -> f64 {
    let most = |f: fn(&jolteon_ir::KilnGraph) -> u32| scene.materials.iter().filter_map(|m| m.kiln_graph.as_deref()).map(f).max().map(f64::from);
    let Some(all) = most(|g| g.load) else { return 0.0 };
    (all * points as f64 + most(|g| g.alpha_load).unwrap_or(0.0) * holes as f64).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_frame_once_and_keep_to_the_pace() {
        // the last: a graph a lot cheaper than its upper bound
        for (load, w, h, speed) in [(50.0, 1920, 1080, 1e10), (7e4, 1920, 1080, 1e10), (8e4, 1280, 960, 1e8), (2e6, 1917, 1079, 1e11), (1e9, 40, 30, 1e9), (1e4, 7, 5, 1e9), (8e4, 1280, 960, 4e11)] {
            let (pace, mut seen, mut n) = (Pace::default(), vec![0u8; w * h], 0);
            pace.run_clocked(&[(load, w, h)], &mut |_, _, tiles| {
                let units: f64 = tiles.iter().map(|t| load * (t[2] * t[3]) as f64).sum();
                for &[x, y, tw, th] in &tiles {
                    assert!(x % 8 == 0 && y % 8 == 0);
                    assert!(load * (tw * th) as f64 <= DISPATCH_MOST || (tw <= 8 && th <= 8), "{load} {speed}: {tw} x {th}");
                    (0..tw * th).for_each(|i| seen[(y + i / tw) * w + x + i % tw] += 1);
                }
                // the first ones find out how fast the GPU is
                assert!(n < 2 || units / speed <= SUBMIT_SECONDS * 1.1 || (tiles.len() == 1 && tiles[0][2] <= 8) || units <= SUBMIT_FIRST * 0.1, "{load} {speed}: {units}");
                n += 1;
                Ok(units / speed + if n == 6 { 0.3 } else { 3e-4 }) // another program had the GPU for a moment
            }).expect("run");
            assert!(seen.iter().all(|&n| n == 1), "{load}");
            // no more submissions than the work needs, though each costs 0.3 ms
            let need = load * (w * h) as f64 / (speed * SUBMIT_SECONDS).min(SUBMIT_MOST);
            assert!((n as f64) < 2.0 * need + 60.0 || load * 64.0 > SUBMIT_SECONDS * speed * 0.3, "{load} {speed}: {n} submissions, {need} needed");
        }
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn the_interpreter_has_no_one_case_switches() {
        let spv = include_bytes!("../../vulkan/spv/kernel_kiln_mat_eval.spv");
        let w: Vec<u32> = spv.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
        let (mut i, mut switches, mut bare) = (5, 0, 0);
        while i < w.len() {
            let (op, n) = (w[i] & 0xffff, (w[i] >> 16) as usize);
            switches += (op == 251) as u32;
            bare += (op == 251 && n == 3) as u32;
            i += n.max(1);
        }
        assert!(switches > 0, "no OpSwitch at all: not the interpreter?");
        assert_eq!(bare, 0, "early returns in kiln_mat.metal");
    }

    #[test]
    fn passes_without_graphs_share_a_submission() {
        let (light, graph) = ((0.0, 64, 64), (10.0, 64, 64));
        let calls = |p: &[(f64, usize, usize)]| {
            let mut v = vec![];
            Pace::default().run(p, &mut |i, n, t| { v.push((i, n, t.len())); Ok(()) }).expect("run");
            v
        };
        assert_eq!(calls(&[light; 5]), [(0, 5, 0)]);
        assert_eq!(calls(&[light, graph, light, light]), [(0, 1, 0), (1, 1, 1), (2, 2, 0)]);
    }
}

/// Whether a graph drives alpha: the `*_mata` kernels, which also run graphs in the alpha test.
pub fn has_alpha(scene: &Scene) -> bool {
    scene.kiln_graph_parts() & 4 != 0
}

/// kiln patch m03: fast mode runs graphs in small kernels of their own (`kiln_mat_hits.metal`) right before
/// `kernel_realtime`, which reads what they left. Kernels already made, and the buffer for `km_aux`.
#[derive(Default)]
pub(crate) struct FastGraphs {
    pso: RefCell<Vec<(&'static str, bool, Rc<ComputePipeline>)>>,
    aux: RefCell<Option<(usize, Rc<Buffer>)>>,
}

/// What a `kernel_realtime` pass gets besides the caller's arguments: the graph passes in front of it and argument 19.
#[derive(Clone)]
pub(crate) struct Before {
    passes: Vec<Rc<ComputePipeline>>,
    aux: Option<Rc<Buffer>>,
}

pub(crate) type Pass<'a> = (&'a ComputePipeline, &'a [Arg<'a>], usize, usize);

/// Call `run` with the graph passes put into `passes`.
pub(crate) fn with_graphs<R>(passes: &[(&ComputePipeline, &[Arg<'_>], usize, usize)], run: impl FnOnce(&[Pass<'_>]) -> R) -> R {
    let before: Vec<Option<Before>> = passes.iter().map(|p| p.0.before.borrow().clone()).collect();
    if before.iter().all(Option::is_none) {
        return run(passes);
    }
    let args: Vec<Vec<Arg<'_>>> = passes
        .iter()
        .zip(&before)
        .map(|(p, b)| {
            let Some(b) = b else { return vec![] };
            // without graphs nothing reads argument 19: any buffer will do
            p.1.iter().copied().chain([b.aux.as_deref().map_or(p.1[15], Arg::Buffer)]).collect()
        })
        .collect();
    let mut all: Vec<Pass<'_>> = vec![];
    for ((p, b), a) in passes.iter().zip(&before).zip(&args) {
        let Some(b) = b else {
            all.push(*p);
            continue;
        };
        all.extend(b.passes.iter().map(|g| (&**g, &a[..], p.2, p.3)));
        all.push((p.0, a, p.2, p.3));
    }
    run(&all)
}

fn object_has_graph(scene: &Scene, oi: usize) -> bool {
    let o = &scene.objects[oi];
    let hit = |m: u32| scene.materials.get(m as usize).is_some_and(|m| m.kiln_graph.is_some());
    match o.material_override {
        Some(m) => hit(m),
        None => scene.meshes.get(o.mesh_idx).is_some_and(|m| m.tri_materials.is_empty() && hit(0) || m.tri_materials.iter().any(|&m| hit(m))),
    }
}

/// Objects with a graph keep their own instance: the graph reads object space, which a merged static mesh has lost.
pub fn own_instances(scene: &Scene, dynamic: &[bool]) -> Vec<bool> {
    let mut d = dynamic.to_vec();
    if has_graphs(scene) {
        d.resize(scene.objects.len(), false);
        (0..d.len()).for_each(|oi| d[oi] |= object_has_graph(scene, oi));
    }
    d
}

/// Blender's Object Info > Random: `hash_uint2(hash_string(name), 0) / 0xFFFFFFFF`.
fn object_random(name: &str) -> f32 {
    let kx = name.bytes().fold(0u32, |i, c| i.wrapping_mul(37).wrapping_add(c as u32));
    let base = 0xdeadbeefu32.wrapping_add(2 << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (base.wrapping_add(kx), base, base);
    let step = |x: &mut u32, y: u32, k: u32| *x = (*x ^ y).wrapping_sub(y.rotate_left(k));
    step(&mut c, b, 14);
    step(&mut a, c, 11);
    step(&mut b, a, 25);
    step(&mut c, b, 16);
    step(&mut a, c, 4);
    step(&mut b, a, 14);
    step(&mut c, b, 24);
    c as f32 / u32::MAX as f32
}

/// Append the graph data of `scene` to the material-id words.
pub fn append(scene: &Scene, plan: &InstancedScenePlan, deform: &[bool], words: &mut Vec<u32>) -> MatSlots {
    let mut s = MatSlots::default();
    if !has_graphs(scene) {
        return s;
    }
    let table = words.len();
    let slots = plan.obj_tlas.iter().filter(|&&t| t != u32::MAX).max().map_or(0, |&t| t as usize + 1);
    words.resize(table + slots * 8, 0);
    let uses_gen = scene.materials.iter().any(|m| m.kiln_graph.as_ref().is_some_and(|g| g.uses_gen));
    for (oi, o) in scene.objects.iter().enumerate() {
        let slot = plan.obj_tlas.get(oi).copied().unwrap_or(u32::MAX);
        if slot == u32::MAX || !object_has_graph(scene, oi) {
            continue;
        }
        let mesh = &scene.meshes[o.mesh_idx];
        // the mesh's texture space in Blender's axes (BKE_mesh_texspace_calc): a flat side counts as size 1
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &mesh.positions {
            for (k, v) in [p.x, -p.z, p.y].into_iter().enumerate() {
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
            }
        }
        let at = table + slot as usize * 8;
        for k in 0..3 {
            let (mid, half) = ((lo[k] + hi[k]) * 0.5, (hi[k] - lo[k]) * 0.5);
            let half = if half.abs() < 1e-5 { 1.0 } else { half };
            words[at + k] = (mid - half).to_bits();
            words[at + 3 + k] = (0.5 / half).to_bits();
        }
        words[at + 6] = object_random(&o.name).to_bits();
        if uses_gen && deform.get(oi).copied().unwrap_or(false) {
            words[at + 7] = words.len() as u32;
            words.extend(mesh.positions.iter().flat_map(|p| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]));
        }
    }
    for (mi, m) in scene.materials.iter().enumerate() {
        let Some(g) = &m.kiln_graph else { continue };
        let at = words.len();
        words.extend_from_slice(&g.words);
        words[at + 5] = table as u32;
        s.programs.push((mi, at as u32));
        s.time.extend(g.time.iter().map(|&(w, sec)| (at + w as usize, sec)));
    }
    s
}

impl MatSlots {
    /// Point the packed materials at their programs.
    pub fn link(&self, mats: &mut [GpuMaterial]) {
        for &(mi, at) in &self.programs {
            if let Some(m) = mats.get_mut(mi) {
                m.shader_range[0] = at;
                m.shader_range[1] = 1 << 31;
            }
        }
    }

    /// Write the time into the programs; false when nothing changed.
    pub fn set_time(&mut self, words: &mut [u32], seconds: f32, frame: f32) -> bool {
        if self.time.is_empty() || self.last == Some((seconds, frame)) {
            return false;
        }
        self.last = Some((seconds, frame));
        for &(w, sec) in &self.time {
            words[w] = if sec { seconds } else { frame }.to_bits();
        }
        true
    }
}

impl GpuContext {
    /// `kernel_realtime` for a picture of `pixels`, with the graph passes in front of it when the scene has graphs.
    pub(crate) fn pso_fast(&self, scene: &Scene, pixels: usize) -> Result<&ComputePipeline, String> {
        let p = self.pso_realtime_for(scene)?;
        let parts = scene.kiln_graph_parts();
        let mut before = Before { passes: vec![], aux: None };
        let holes = parts & 4 != 0;
        let mut pass = |name: &'static str, alpha: bool, points: u32, tests: u32| -> Result<(), String> {
            let mut made = self.kiln_fast.pso.borrow_mut();
            let at = match made.iter().position(|p| (p.0, p.1) == (name, alpha)) {
                Some(i) => i,
                None => {
                    made.push((name, alpha, Rc::new(self.mat_pipeline(name, alpha)?)));
                    made.len() - 1
                }
            };
            made[at].2.load.set(load(scene, points, tests));
            before.passes.push(made[at].2.clone());
            Ok(())
        };
        if parts != 0 {
            // a ray may cross several cut-out layers
            pass("kernel_kiln_mat_hits", holes, 0, 2 * holes as u32)?;
            pass("kernel_kiln_mat_surf", false, 1, 0)?;
        }
        if parts & 6 != 0 {
            pass("kernel_kiln_mat_rays", holes, 0, 8 * holes as u32)?;
        }
        if parts & 2 != 0 {
            pass("kernel_kiln_mat_surf", false, 1, 0)?;
        }
        if parts & 6 != 0 {
            let mut aux = self.kiln_fast.aux.borrow_mut();
            if aux.as_ref().is_none_or(|a| a.0 < pixels) {
                *aux = None; // free the old one first
                *aux = Some((pixels, Rc::new(self.device.new_device_buffer(pixels * 64)?)));
            }
            before.aux = aux.as_ref().map(|a| a.1.clone());
        }
        p.before.replace(Some(before));
        Ok(p)
    }

    /// The pipeline of `name` built with the graph interpreter.
    pub(crate) fn mat_pipeline(&self, name: &'static str, alpha: bool) -> Result<ComputePipeline, String> {
        #[cfg(target_os = "macos")]
        {
            // the fast mode's kernels are built with KM_HOOK (kiln patch m03), the path tracer's two with KM_PATH (m15)
            let fast = matches!(name, "kernel_kiln_mat_hits" | "kernel_kiln_mat_surf" | "kernel_kiln_mat_rays");
            let path = matches!(name, "kernel_kiln_mat_path" | "kernel_kiln_mat_trace");
            let slot = &self.lib_mat[if path { 4 + alpha as usize } else { alpha as usize + 2 * fast as usize }];
            if slot.get().is_none() {
                let mut defines = String::from("#define KILN_RICH 1\n#define KILN_MAT 1\n#define KM_FN __attribute__((noinline))\n#define KM_LOOP\n");
                defines += if path { "#define KM_PATH 1\n" } else { "" };
                defines += if alpha { "#define KM_ALPHA 1\n" } else { "" };
                defines += if fast { "#define KM_HOOK 1\n" } else { "" };
                let src = graph_source(&defines, false);
                let lib = self.device.new_library_with_source(&src)?;
                let _ = slot.set(lib);
            }
            let p = self.device.new_compute_pipeline(slot.get().expect("just set"), name)?;
            p.based.set(true);
            Ok(p)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let n = match (name, alpha) {
                ("kernel_kiln_mat_hits", false) => "kernel_kiln_mat_hits_mat",
                ("kernel_kiln_mat_hits", true) => "kernel_kiln_mat_hits_mata",
                ("kernel_kiln_mat_rays", false) => "kernel_kiln_mat_rays_mat",
                ("kernel_kiln_mat_rays", true) => "kernel_kiln_mat_rays_mata",
                ("kernel_kiln_transparent", false) => "kernel_kiln_transparent_mat",
                ("kernel_kiln_transparent", true) => "kernel_kiln_transparent_mata",
                (n, _) => n,
            };
            self.device.new_compute_pipeline(&self.lib, n)
        }
    }

    /// Compile the kernel called `name` and nothing else. For timing the driver (`examples/mat_pipes.rs`).
    #[cfg(not(target_os = "macos"))]
    pub fn kiln_compile(&self, name: &'static str, quick: bool) -> Result<(), String> {
        self.device.new_compute_pipeline(&self.lib, name)?.warm(quick)
    }

    /// Run one program on a list of points: `(position + u, normal + v)` to `(base rgb, alpha)`. For tests and tools:
    /// object, generated and world position are all the given position.
    pub fn kiln_mat_eval(&self, program: &[u32], load: u32, points: &[[[f32; 4]; 2]]) -> Result<Vec<[f32; 4]>, String> {
        let pso = self.mat_pipeline("kernel_kiln_mat_eval", false)?;
        let words = self.device.new_buffer_from_slice(program)?;
        let flat: Vec<[f32; 4]> = points.iter().flatten().copied().collect();
        let ins = self.device.new_buffer_from_slice(&flat)?;
        let params = self.device.new_buffer_from_slice(&[[points.len() as u32, 0u32, 0, 0]])?;
        let (descs, pixels) = (self.device.new_buffer_from_slice(&[[0u32, 1, 1, 0]])?, self.device.new_buffer_from_slice(&[255u8; 16])?);
        let out = self.device.new_readback_buffer(points.len().max(1) * 16)?;
        pso.load.set(load as f64);
        let args = [Arg::Buffer(&words), Arg::Buffer(&ins), Arg::Buffer(&params), Arg::Buffer(&descs), Arg::Buffer(&pixels), Arg::Buffer(&out)];
        self.queue.dispatch_2d_args_sync(&pso, &args, 256, points.len().div_ceil(256).max(1))?;
        Ok(out.as_slice::<[f32; 4]>(points.len()).to_vec())
    }
}

/// kiln patch m15: paths in flight at once are a tile of `SIDE` x `SIDE` pixels (`KM_SIDE` in kiln_mat_path.metal), with
/// `STATE` + `CHAN` (+ `RAYS`, where graphs cut holes) words of 16 bytes each. `ROUNDS` = most times a submission runs the graphs.
const SIDE: usize = 512;
const STATE: usize = 26;
const CHAN: usize = 6;
const RAYS: usize = 25;
const ROUNDS: usize = 8;
/// kiln patch w03: a run of the path tracer that takes longer than this many seconds gets submissions of its own (`SHORT`).
const SHORT_RUN: f64 = 0.25;

/// Far more than samples x bounces of one call: a fault, not a picture.
const MOST_ROUNDS: usize = 200_000;

/// The path tracer in two kernels: it stops in front of a graph, the graph runs, it goes on.
pub(crate) struct Paths {
    /// Whole and lean (kiln patch k159).
    pause: [std::cell::OnceCell<ComputePipeline>; crate::upload::BUILDS.len()],
    graph: ComputePipeline,
    state: Buffer,
    channels: Buffer,
    /// Buffer `i` holds the number `i`: which run of the tile this is (0 = the first); the second row for cut-outs.
    round: [Vec<Buffer>; 2],
    /// With graphs that cut holes: the kernel that follows the rays, and the light rays. `none` stands in without.
    holes: std::cell::OnceCell<(ComputePipeline, Buffer)>,
    none: Buffer,
    /// Set to 1 at `i` by a path that waits after run `i`.
    left: RefCell<Buffer>,
}

/// `source` with every kernel starting at the offset in buffer 30.
#[cfg(target_os = "macos")]
pub(crate) fn with_offset(source: &str) -> String {
    source.replace(
        "    uint2 gid [[thread_position_in_grid]]\n) {\n",
        "    uint2 km_gid [[thread_position_in_grid]],\n    constant uint2& km_base [[buffer(30)]]\n) {\n    uint2 gid = km_gid + km_base;\n",
    )
}

/// The source with the graph interpreter; `pause` = of the path tracer that stops at every graph.
#[cfg(target_os = "macos")]
fn graph_source(defines: &str, pause: bool) -> String {
    let mut src = crate::shader_preamble::generate() + defines;
    for line in super::MSL_SOURCE.lines() {
        src += match line.strip_prefix("//@include ") {
            Some("kiln_mat.metal") => include_str!("../kiln_mat.metal"),
            Some("kiln_mat_shade.metal") => include_str!("../kiln_mat_shade.metal"),
            Some("kiln_mat_eval.metal") if !pause => include_str!("../kiln_mat_eval.metal"),
            Some("kiln_mat_hits.metal") if !pause => include_str!("../kiln_mat_hits.metal"),
            Some("kiln_mat_path.metal") => include_str!("../kiln_mat_path.metal"),
            _ => line,
        };
        src.push('\n');
    }
    // every kernel starts at a tile offset (Vulkan has vkCmdDispatchBase, Metal nothing alike)
    with_offset(&src)
}

/// kiln patch k160: what makes the source the path tracer `build` of `BUILDS`.
#[cfg(target_os = "macos")]
pub(crate) fn build_defines(build: usize) -> String {
    format!("#define KILN_RICH 1\n#define KILN_PARTS {}u\n", crate::upload::BUILDS[build].1)
}

impl GpuContext {
    /// The path tracer `build` that stops at every material graph.
    pub(crate) fn pause_pipeline(&self, build: usize) -> Result<ComputePipeline, String> {
        #[cfg(target_os = "macos")]
        {
            let src = graph_source(&(build_defines(build) + "#define KM_PATH 1\n"), true);
            let p = self.device.new_compute_pipeline(&self.device.new_library_with_source(&src)?, "kernel_pathtrace")?;
            p.based.set(true);
            Ok(p)
        }
        #[cfg(not(target_os = "macos"))]
        self.device.new_path_tracer("kernel_pathtrace_pause", build)
    }

    /// The path tracer for `scene`; `None` = the kernels of `trace_graphs`.
    pub(crate) fn path_tracer(&self, gpu: &super::GpuUploadedScene, scene: &Scene) -> Result<Option<&ComputePipeline>, String> {
        use crate::upload::{kiln_build, kiln_parts, kiln_trial, BUILDS, PARTS};
        // one build for all pictures of a scene: what an earlier one needed stays (`Session::load` starts anew)
        let need = kiln_parts(scene, gpu.kiln_particles, kiln_trial(|k| std::env::var_os(k).is_some())) | BUILDS[self.kiln_build.get()].1;
        // the whole one is the last but one; water needs the last (k110)
        let build = kiln_build(if self.kiln_whole.get() { need | BUILDS[BUILDS.len() - 2].1 } else { need });
        if std::env::var_os("JOLTEON_PROFILE").is_some() && (build != self.kiln_build.get() || build == 0) {
            let parts: Vec<&str> = PARTS.iter().enumerate().filter(|(i, _)| need >> i & 1 == 1).map(|(_, p)| p.0).collect();
            eprintln!("path tracer: {}, the scene needs [{}]", BUILDS[build].0, parts.join(", "));
        }
        self.kiln_build.set(build);
        if has_graphs(scene) {
            return Ok(None);
        }
        #[cfg(target_os = "macos")]
        if self.tiles_on() {
            return self.pso_tiled(build).map(Some);
        }
        self.pso_path(build).map(Some)
    }

    /// Compile the path tracer that `scene` takes, or the one that most scenes take, and nothing else.
    pub(crate) fn warm_path(&self, scene: Option<(&super::GpuUploadedScene, &Scene)>) -> Result<(), String> {
        let Some((gpu, scene)) = scene else { return self.pso_path(0)?.ready() };
        match self.path_tracer(gpu, scene)? {
            Some(p) => p.ready(),
            None => {
                let (p, pause, holes) = self.graph_tracers(scene)?;
                [pause, &p.graph].into_iter().chain(holes.map(|h| &h.0)).try_for_each(ComputePipeline::ready)
            }
        }
    }

    /// Path-trace `w` x `h` pixels with what `path_tracer` chose.
    pub(crate) fn trace(&self, pso: Option<&ComputePipeline>, scene: &Scene, args: &[Arg<'_>], w: usize, h: usize) -> Result<(), String> {
        match pso {
            Some(p) if self.tiles_on() => self.trace_tiles(p, args, w, h, self.tile_cover(w, h).unwrap_or_default()),
            Some(p) if SHORT => self.trace_tiles(p, args, w, h, vec![[0, 0, w, h]]), // kiln patch w03
            Some(p) => self.queue.dispatch_2d_args_sync(p, args, w, h),
            None => self.trace_graphs(scene, args, w, h),
        }
    }

    fn kiln_paths(&self) -> Result<&Paths, String> {
        if self.kiln_paths.get().is_none() {
            let words = |n: usize| self.device.new_device_buffer(SIDE * SIDE * n * 16);
            let row = |cut: u32| (0..=ROUNDS as u32).map(|i| self.device.new_buffer_from_slice(&[i, cut, 0, 0])).collect::<Result<Vec<_>, _>>();
            let p = Paths {
                pause: Default::default(),
                graph: self.mat_pipeline("kernel_kiln_mat_path", false)?,
                state: words(STATE)?,
                channels: words(CHAN)?,
                round: [row(0)?, row(1)?],
                holes: Default::default(),
                none: self.device.new_device_buffer(16)?,
                left: RefCell::new(self.device.new_readback_buffer((ROUNDS + 1) * 4)?),
            };
            let _ = self.kiln_paths.set(p);
        }
        Ok(self.kiln_paths.get().expect("just set"))
    }

    /// What a scene with graphs is traced with: the build that `path_tracer` chose, and the way through cut-outs by graph.
    #[allow(clippy::type_complexity)]
    fn graph_tracers(&self, scene: &Scene) -> Result<(&Paths, &ComputePipeline, Option<&(ComputePipeline, Buffer)>), String> {
        let (p, cut) = (self.kiln_paths()?, has_alpha(scene));
        if cut && p.holes.get().is_none() {
            let _ = p.holes.set((self.mat_pipeline("kernel_kiln_mat_trace", true)?, self.device.new_device_buffer(SIDE * SIDE * RAYS * 16)?));
        }
        let build = self.kiln_build.get();
        let slot = &p.pause[build];
        if slot.get().is_none() {
            let _ = slot.set(self.pause_pipeline(build)?);
        }
        Ok((p, slot.get().expect("just set"), p.holes.get().filter(|_| cut)))
    }

    /// `kernel_pathtrace` with the arguments `args` over `w` x `h` pixels of a scene with graphs: every tile runs until no
    /// path waits for a graph. A submission stays near `SUBMIT_SECONDS`.
    pub(crate) fn trace_graphs(&self, scene: &Scene, args: &[Arg<'_>], w: usize, h: usize) -> Result<(), String> {
        let (p, pause_run, holes) = self.graph_tracers(scene)?;
        let cut = holes.is_some();
        #[cfg(not(target_os = "macos"))]
        for k in [pause_run, &p.graph].into_iter().chain(holes.map(|h| &h.0)) {
            k.handle()?; // the pace is about the GPU, not about compiling
        }
        // with holes: up to six light rays and the way to the next surface, each through a few layers
        let (load, pace) = (load(scene, 1, 8 * cut as u32), &self.queue.pace);
        fn with<'a>(args: &[Arg<'a>], state: &'a Buffer, last: &'a Buffer) -> Vec<Arg<'a>> {
            args.iter().copied().chain([Arg::Buffer(state), Arg::Buffer(last)]).collect()
        }
        let graph_args = with(args, &p.state, &p.channels);
        let ray_args = holes.map(|h| with(args, &p.state, &h.1));
        let rays = holes.map_or(&p.none, |h| &h.1);
        // the graph's passes: with holes the rays of the path come first
        let graph_passes: Vec<Pass<'_>> =
            holes.iter().zip(&ray_args).map(|(k, a)| (&k.0, &a[..], w, h)).chain([(&p.graph, &graph_args[..], w, h)]).collect();
        let (mut submissions, mut longest) = (0u32, 0.0f64);
        // Submit `graph` before each run of the path tracer in `runs`; whether paths wait after the last one, and seconds.
        let mut go = |graph: bool, runs: std::ops::Range<usize>, units: f64| -> Result<(bool, f64), String> {
            let mut left = p.left.borrow_mut();
            left.as_mut_slice::<u32>(ROUNDS + 1).fill(0);
            let pause: Vec<Vec<Arg<'_>>> =
                runs.clone().map(|r| graph_args.iter().copied().chain([Arg::Buffer(&p.round[cut as usize][r]), Arg::Buffer(&left), Arg::Buffer(rays)]).collect()).collect();
            let mut chain: Vec<Pass<'_>> = vec![];
            for (r, a) in runs.clone().zip(&pause) {
                if graph && r > 0 {
                    chain.extend(&graph_passes);
                }
                chain.push((pause_run, a, w, h));
            }
            if chain.is_empty() {
                chain.extend(&graph_passes);
            }
            let start = std::time::Instant::now();
            self.queue.dispatch_2d_chain_sync(&chain)?;
            let s = start.elapsed().as_secs_f64();
            if units > 0.0 {
                pace.done(units, s);
            }
            (submissions, longest) = (submissions + 1, longest.max(s));
            Ok((runs.end > 0 && left.as_slice::<u32>(ROUNDS + 1)[runs.end - 1] != 0, s))
        };
        let set_tiles = |t: Vec<Tile>| graph_passes.iter().for_each(|p| drop(p.0.tiles.replace(t.clone())));
        // kiln patch w03: run `r` of the path tracer alone over `part`, in short submissions; whether paths wait, and seconds
        let alone = |go: &mut dyn FnMut(bool, std::ops::Range<usize>, f64) -> Result<(bool, f64), String>, r: usize, known: Option<f64>, part: &[Tile]| {
            let (mut waits, mut seconds) = (false, 0.0);
            let done = in_parts(part, samples(args), known, &mut |blocks| {
                pause_run.tiles.replace(blocks);
                let (more, s) = go(false, r..r + 1, 0.0)?;
                (waits, seconds) = (waits | more, seconds + s);
                Ok(s)
            });
            pause_run.tiles.replace(part.to_vec());
            done.map(|()| (waits, seconds))
        };
        let mut rounds = 1;
        let wanted = self.tile_cover(w, h); // kiln patch k143
        for (x, y) in (0..h).step_by(SIDE).flat_map(|y| (0..w).step_by(SIDE).map(move |x| (x, y))) {
            let (tw, th) = (SIDE.min(w - x), SIDE.min(h - y));
            let all = load * (tw * th) as f64;
            // the graphs then run over the whole block, where no other path waits
            let part = wanted.as_ref().map_or(vec![[x, y, tw, th]], |r| super::kiln_tiles::inside(r, [x, y, tw, th]));
            if part.is_empty() {
                continue;
            }
            pause_run.tiles.replace(part.clone());
            let (mut waits, mut first, mut done) = (true, 0, 0);
            let mut run = 0.0; // kiln patch w03: seconds of the last run of the path tracer here, the next has less to do
            if SHORT {
                (waits, run) = alone(&mut go, 0, None, &part)?;
                first = 1;
            }
            while waits {
                let most = pace.units.get();
                let apart = all > most || run > SHORT_RUN;
                // the graph in one dispatch per `DISPATCH_MOST`, in as many submissions as it takes
                let (mut tiles, mut units, mut at) = (vec![], 0.0, (0, 0));
                while at.1 < th {
                    let t = Pace::tile((most - units).min(DISPATCH_MOST) / load, tw, th, at.0, at.1);
                    units += load * (t[2] * t[3]) as f64;
                    tiles.push([x + t[0], y + t[1], t[2], t[3]]);
                    at = if at.0 + t[2] >= tw { (0, at.1 + t[3]) } else { (at.0 + t[2], at.1) };
                    if apart && (units >= 0.9 * most || at.1 >= th) {
                        if first == 0 {
                            waits = go(false, 0..1, 0.0)?.0;
                            first = 1;
                        }
                        if !waits {
                            break;
                        }
                        set_tiles(std::mem::take(&mut tiles));
                        go(true, 0..0, units)?;
                        units = 0.0;
                    }
                }
                if !waits {
                    break;
                }
                if apart {
                    (waits, run) = if SHORT { alone(&mut go, 1, Some(run), &part)? } else { (go(false, 1..2, 0.0)?.0, 0.0) };
                    done += 1;
                } else {
                    set_tiles(tiles);
                    let n = rounds.min((most / all) as usize).min((SHORT_RUN / run) as usize).max(1);
                    let (more, s) = go(true, first..n + 1, all * n as f64)?;
                    run = if SHORT { s / n as f64 } else { 0.0 };
                    (waits, first, done) = (more, 1, done + n);
                    rounds = ((SUBMIT_SECONDS * n as f64 / s.max(1e-6)) as usize).clamp(1, (2 * n).min(ROUNDS));
                }
                if done > MOST_ROUNDS {
                    return Err("a path through a material graph does not end".into());
                }
            }
        }
        if std::env::var_os("JOLTEON_PROFILE").is_some() {
            eprintln!("kiln graphs, path tracer: {submissions} submissions, longest {:.1} ms", longest * 1e3);
        }
        Ok(())
    }
}
