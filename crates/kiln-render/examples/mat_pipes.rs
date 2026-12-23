//! How long the Vulkan driver compiles each kernel: `mat_pipes [quick] kernel_realtime kernel_kiln_mat_surf ...`.
//! Nothing is dispatched. Cold or warm depends on the driver's cache (`__GL_SHADER_DISK_CACHE_PATH`).

/// CPU seconds of this process so far, all threads.
#[cfg(target_os = "linux")]
fn cpu() -> f64 {
    let s = std::fs::read_to_string("/proc/self/stat").expect("stat");
    let f: Vec<f64> = s.rsplit(')').next().expect("fields").split_whitespace().skip(11).take(2).filter_map(|v| v.parse().ok()).collect();
    f.iter().sum::<f64>() / 100.0
}

#[cfg(target_os = "linux")]
fn main() {
    let mut names: Vec<String> = std::env::args().skip(1).collect();
    let quick = names.first().is_some_and(|n| n == "quick");
    names.drain(..quick as usize);
    let ctx = jolteon_gpu::GpuContext::new().expect("gpu");
    for n in names {
        let (t, c) = (std::time::Instant::now(), cpu());
        let r = ctx.kiln_compile(n.clone().leak(), quick);
        println!("{n}{}: wall {:.2} s, cpu {:.2} s {}", if quick { " quick" } else { "" }, t.elapsed().as_secs_f64(), cpu() - c, r.err().unwrap_or_default());
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}
