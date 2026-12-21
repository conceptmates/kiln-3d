//! `kiln-blender`: Blender-identical render mode (same as `kiln blender`); see [`kiln_bridge::cli`].
fn main() -> std::process::ExitCode {
    kiln_bridge::cli::run(std::env::args().skip(1).collect())
}
