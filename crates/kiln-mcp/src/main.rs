//! `kiln-mcp [--project scene.kiln]` (same as `kiln mcp`): stdio MCP server; see [`kiln_mcp::cli`].

/// Large blocks go back to the system when they are let go.
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: kiln_io::alloc::Direct = kiln_io::alloc::Direct;

fn main() -> std::process::ExitCode {
    kiln_mcp::cli::run(std::env::args().skip(1).collect())
}
