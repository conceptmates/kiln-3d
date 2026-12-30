//! kiln patch m04: compiling the kernels ahead (`kiln warm`), and saying so when a render has to wait for it.
use super::GpuContext;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

/// The kernels Kiln renders with, slowest to compile first; `GRAPHS` for material graphs, `BLENDED_GRAPHS` for them in
/// blended layers (name, cut-outs).
pub const KERNELS: [&str; 37] = [
    "kernel_realtime", "kernel_kiln_transparent", "kernel_shadow_denoise", "kernel_tonemap_cas",
    "kernel_kiln_passes", "kernel_kiln_lineart_edges", "kernel_kiln_lineart_draw", "kernel_kiln_ssr_copy", "kernel_kiln_accum",
    "kernel_kiln_film", "kernel_kiln_fxaa", "kernel_kiln_deform", "kernel_kiln_bloom_prefilter", "kernel_kiln_bloom_down",
    "kernel_kiln_bloom_up", "kernel_kiln_bloom_apply", "kernel_kiln_dof_coc", "kernel_kiln_dof_tile", "kernel_kiln_dof_gather",
    "kernel_kiln_tiles_measure", "kernel_kiln_tiles_decide", "kernel_kiln_mb_save", "kernel_kiln_mb_velocity", "kernel_kiln_mb_tile",
    "kernel_kiln_mb_accum", "kernel_kiln_mb_resolve", "kernel_kiln_mb_swap", "kernel_kiln_mb_pick",
    "kernel_rr_sharc_pre", "kernel_rr_kpcn_diffuse", "kernel_rr_spec_filter", "kernel_rr_remod",
    "kernel_kiln_copies", "kernel_kiln_particle_move", "kernel_kiln_linear_in", "kernel_kiln_linear_out",
    "kernel_kiln_strands",
];
pub const GRAPHS: [(&str, bool); 7] = [
    ("kernel_kiln_mat_trace", true), ("kernel_kiln_mat_path", false),
    ("kernel_kiln_mat_rays", true), ("kernel_kiln_mat_hits", true), ("kernel_kiln_mat_surf", false), ("kernel_kiln_mat_rays", false),
    ("kernel_kiln_mat_hits", false),
];
pub const BLENDED_GRAPHS: [(&str, bool); 2] = [("kernel_kiln_transparent", false), ("kernel_kiln_transparent", true)];

static QUIET: AtomicBool = AtomicBool::new(false);
/// Compiles that take longer than a moment right now, and when the first one of this process was noticed.
static WAITING: AtomicUsize = AtomicUsize::new(0);
static SINCE: OnceLock<Instant> = OnceLock::new();
/// Milliseconds spent in such compiles so far.
static WAITED: AtomicU64 = AtomicU64::new(0);

/// What a render waits for while the driver compiles.
pub const PREPARING: &str = "preparing the graphics card, first time only, can take some minutes";

/// A render waits for the driver to compile the kernels, for so long.
pub fn preparing() -> Option<Duration> {
    (WAITING.load(Ordering::Relaxed) > 0).then(|| SINCE.get().map(Instant::elapsed))?
}

/// How long this process has waited for the driver so far: no part of what a picture takes.
pub fn waited() -> Duration {
    Duration::from_millis(WAITED.load(Ordering::Relaxed))
}

/// Run `compile`. When it takes longer than a moment (nothing in the driver's cache), say once why the render waits;
/// [`preparing`] knows it meanwhile.
pub(crate) fn noticed<R>(compile: impl FnOnce() -> R) -> R {
    if QUIET.load(Ordering::Relaxed) {
        return compile();
    }
    let t = Instant::now();
    let (done, wait) = mpsc::channel::<()>();
    let say = std::thread::spawn(move || {
        if wait.recv_timeout(Duration::from_millis(1000)) != Err(mpsc::RecvTimeoutError::Timeout) {
            return false;
        }
        if SINCE.set(Instant::now()).is_ok() {
            eprintln!("{PREPARING} (`kiln warm` does it ahead)");
        }
        WAITING.fetch_add(1, Ordering::Relaxed);
        let _ = wait.recv();
        WAITING.fetch_sub(1, Ordering::Relaxed);
        true
    });
    let r = compile();
    drop(done);
    if say.join().is_ok_and(|long| long) {
        WAITED.fetch_add(t.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    r
}

/// One thing to compile: a kernel (`Some(cut-outs)` = with material graphs), or a build of the path tracer (true = for graphs).
#[derive(Clone, Copy)]
enum Job {
    Kernel(&'static str, Option<bool>),
    Path(usize, bool),
}

/// kiln patch k160: first what most scenes need, so a picture that starts meanwhile finds it in the cache; the builds of the path
/// tracer for the other scenes last, slowest first, and the one for water after them: few scenes have any.
fn jobs(blended: bool) -> Vec<Job> {
    let graphs = |list: &'static [(&'static str, bool)]| list.iter().map(|&(n, alpha)| Job::Kernel(n, Some(alpha)));
    let pair = |b| [Job::Path(b, false), Job::Path(b, true)];
    let kernels = KERNELS.iter().map(|n| Job::Kernel(n, None));
    let rich = |n| cfg!(not(target_os = "macos")).then_some(Job::Kernel(n, None)); // k84, and k227: the spray of a sea
    let small = pair(0).into_iter().chain(kernels).chain(rich("kernel_realtime_rich")).chain(graphs(&GRAPHS));
    let sea = crate::upload::BUILDS.len() - 1;
    let slow = (1..sea).rev().chain([sea]).flat_map(pair);
    small.chain(slow).chain(rich("kernel_kiln_transparent_rich")).chain(graphs(&BLENDED_GRAPHS).filter(|_| blended)).collect()
}

impl GpuContext {
    /// Compile the kernels into the driver's cache; `blended` = also `BLENDED_GRAPHS`. `progress(done, all, last kernel, its seconds)`.
    pub fn kiln_warm(&self, blended: bool, progress: &mut dyn FnMut(usize, usize, &str, f32)) -> Result<(), String> {
        QUIET.store(true, Ordering::Relaxed);
        let make = |job: Job| match job {
            Job::Kernel(n, Some(alpha)) => self.mat_pipeline(n, alpha),
            Job::Kernel(n, None) => self.device.new_compute_pipeline(&self.lib, n),
            Job::Path(b, true) => self.pause_pipeline(b),
            Job::Path(b, false) => self.path_pipeline(b),
        };
        let all = jobs(blended);
        #[cfg(not(target_os = "macos"))]
        return crate::vulkan::compile_all(&all.into_iter().map(make).collect::<Result<Vec<_>, _>>()?, progress);
        #[cfg(target_os = "macos")] // Metal compiles a pipeline when it is made
        {
            for (i, &job) in all.iter().enumerate() {
                let t = std::time::Instant::now();
                make(job)?;
                let name = if let Job::Kernel(n, _) = job { n } else { "kernel_pathtrace" };
                progress(i + 1, all.len(), name, t.elapsed().as_secs_f32());
            }
            self.pso_rich()?;
            self.rich_pipeline("kernel_kiln_transparent").map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_compile_is_known_while_it_runs() {
        assert_eq!((noticed(|| preparing()), waited()), (None, Duration::ZERO));
        let seen = noticed(|| {
            std::thread::sleep(Duration::from_millis(1300));
            preparing()
        });
        assert!(seen.is_some_and(|d| d < Duration::from_secs(9)), "{seen:?}");
        assert_eq!(preparing(), None);
        assert!(waited() >= Duration::from_millis(1300) && waited() < Duration::from_secs(9), "{:?}", waited());
    }

    #[test]
    fn what_most_scenes_need_comes_first() {
        let all = jobs(true);
        assert!(matches!(all[..2], [Job::Path(0, false), Job::Path(0, true)]));
        let builds: Vec<usize> = all.iter().enumerate().filter(|(_, j)| matches!(j, Job::Path(..))).map(|(i, _)| i).collect();
        assert_eq!(builds.len(), 2 * crate::upload::BUILDS.len());
        assert!(builds[2..].iter().all(|i| *i > KERNELS.len() + GRAPHS.len()), "{builds:?}");
    }

    /// Every kernel the build makes is compiled ahead, or listed here as one no Kiln render uses.
    #[test]
    fn the_list_has_every_kernel() {
        let made = concat!(include_str!("../../vulkan/spv/kernels.rs"), include_str!("../../vulkan/kiln/spv/kiln_kernels.rs"));
        let graphs: Vec<String> = GRAPHS.iter().chain(&BLENDED_GRAPHS).flat_map(|g| ["", "_mat", "_mata"].map(|e| format!("{}{e}", g.0))).collect();
        let other = ["kernel_pathtrace", "kernel_pathtrace_pause", "kernel_copy_prev_nd", "kernel_kiln_mat_eval", "kernel_sr_analysis", "kernel_sr_resolve", "kernel_tonemap_cas_sr"];
        let missing: Vec<&str> = made
            .split('"')
            .filter(|n| n.starts_with("kernel_") && !n.ends_with(".spv") && !n.ends_with("_rich"))
            .filter(|n| !KERNELS.contains(n) && !graphs.iter().any(|g| g == n) && !other.contains(n))
            .collect();
        assert!(missing.is_empty(), "not in KERNELS: {missing:?}");
        let gone: Vec<_> = KERNELS.iter().filter(|k| !made.contains(&format!("\"{k}\""))).collect();
        assert!(gone.is_empty(), "no such kernel: {gone:?}");
    }
}
