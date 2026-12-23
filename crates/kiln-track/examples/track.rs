//! `kiln track` alone, without the rest of Kiln: quick to build.
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    kiln_track::cli::run(&args)
}
