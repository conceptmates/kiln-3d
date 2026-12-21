//! `kiln-plugin`: list, install and run Kiln plugins (same as `kiln plugin`); see [`kiln_plugin::cli`].
fn main() -> std::process::ExitCode {
    kiln_plugin::cli::run(std::env::args().skip(1).collect())
}
