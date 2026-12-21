//! `kiln-mcp [--project scene.kiln]` (same as `kiln mcp`): stdio MCP server; see [`kiln_mcp::cli`].
fn main() -> std::process::ExitCode {
    kiln_mcp::cli::run(std::env::args().skip(1).collect())
}
