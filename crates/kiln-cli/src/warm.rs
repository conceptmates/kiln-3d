//! `kiln warm`: compile the renderer's GPU kernels ahead, so the first render does not wait for the driver.
use std::process::ExitCode;

#[cfg(feature = "render")]
pub fn run(rest: &[String]) -> ExitCode {
    use std::io::{IsTerminal, Write};
    if let Some(a) = rest.iter().find(|a| *a != "--graphs") {
        eprintln!("E_ARG: unknown argument '{a}'; hint: kiln warm [--graphs] (--graphs: also material graphs on blended surfaces)");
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

#[cfg(not(feature = "render"))]
pub fn run(_: &[String]) -> ExitCode {
    crate::not_built("render", "warm")
}
