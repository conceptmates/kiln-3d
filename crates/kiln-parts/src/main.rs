//! `kiln-parts`: the standard parts library CLI (same as `kiln parts`); see [`kiln_parts::cli`].
fn main() -> std::process::ExitCode {
    kiln_parts::cli::run(std::env::args().skip(1).collect())
}
