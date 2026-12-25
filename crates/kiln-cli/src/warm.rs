//! `kiln warm`: compile the renderer's GPU kernels ahead, so the first render does not wait for the driver.
use std::process::ExitCode;

#[cfg(feature = "render")]
pub fn run(rest: &[String]) -> ExitCode {
    use std::io::{IsTerminal, Write};
    if let [scene] = rest {
        if !scene.starts_with("--") {
            return one_scene(scene);
        }
    }
    if let Some(a) = rest.iter().find(|a| *a != "--graphs") {
        eprintln!("E_ARG: unknown argument '{a}'; hint: kiln warm [scene.kiln | --graphs] (a scene: only what it needs; --graphs: also material graphs on blended surfaces)");
        return ExitCode::from(2);
    }
    let (t, tty) = (std::time::Instant::now(), std::io::stderr().is_terminal());
    eprintln!("preparing the renderer, once per machine and driver: this can take minutes");
    let warmed = kiln_render::Session::new().and_then(|s| {
        s.warm_all(!rest.is_empty(), &mut |i, n, kernel, secs| {
            let line = format!("{i}/{n} kernels, {:.0} s (last: {kernel} {secs:.1} s)", t.elapsed().as_secs_f32());
            if tty {
                eprint!("\r{line:<78}");
                let _ = std::io::stderr().flush();
            } else if i == n || secs > 5.0 {
                eprintln!("{line}");
            }
        })
    });
    if tty {
        eprintln!();
    }
    match warmed {
        Ok(()) => {
            println!("ready in {:.0} s", t.elapsed().as_secs_f32());
            if rest.is_empty() {
                println!("not included: material graphs on blended surfaces (alpha=blend); `kiln warm --graphs` compiles them too");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// What one scene needs, and nothing else: a tiny picture of it in both modes asks the driver for exactly that.
#[cfg(feature = "render")]
fn one_scene(scene: &str) -> ExitCode {
    let t = std::time::Instant::now();
    let out = std::env::temp_dir().join(format!("kiln_warm_{}.png", std::process::id()));
    let mut kept = None;
    for mode in ["fast", "pt"] {
        let args = [scene, "--mode", mode, "--res", "64x36", "--spp", "1", "-o", &out.to_string_lossy()].map(String::from);
        let r = crate::render::once(&args, kept.take());
        let _ = std::fs::remove_file(&out);
        match r {
            Ok((k, 0)) => kept = k,
            Ok((k, code)) => kiln_mcp::jobs::end(k, code),
            Err(code) if code == ExitCode::SUCCESS => {}
            Err(code) => return code,
        }
    }
    println!("ready for {scene} in {:.0} s", t.elapsed().as_secs_f32());
    kiln_mcp::jobs::end(kept, 0)
}

#[cfg(not(feature = "render"))]
pub fn run(_: &[String]) -> ExitCode {
    crate::not_built("render", "warm")
}
