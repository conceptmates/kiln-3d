//! `kiln-view` (same as `kiln view`): see `kiln-view --help`, docs/VIEWER.md and [`kiln_viewer::cli::run`].
fn main() -> std::process::ExitCode {
    kiln_viewer::cli::run(std::env::args().skip(1).collect())
}
