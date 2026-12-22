//! The `kiln-mcp` / `kiln mcp` entry: `[--project scene.kiln|scene.glb]`, then the stdio MCP server
//! (stdout is protocol, logs go to stderr). `KILN_MCP_BACKEND=stub` selects the test backends.
use std::process::ExitCode;

/// Usage line.
pub const USAGE: &str =
    "usage: kiln mcp | kiln-mcp [--project scene.kiln|scene.glb]   (stdio MCP server)";

/// Parse `args` (without the program name) and serve MCP on stdin/stdout until stdin closes.
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_mcp::cli::run(vec!["--bogus".into()]), ExitCode::from(2));
/// assert_eq!(kiln_mcp::cli::run(vec!["--version".into()]), ExitCode::SUCCESS);
/// ```
pub fn run(args: Vec<String>) -> ExitCode {
    let mut a = args.into_iter();
    let mut project = None;
    while let Some(x) = a.next() {
        match x.as_str() {
            "--project" | "-p" => project = a.next(),
            "--version" | "-V" => {
                println!("kiln-mcp {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    // `particles ... code=<plugin>` lines
    #[cfg(feature = "plugins")]
    kiln_plugin::particles::register();
    let mut srv = crate::Server::new(crate::Config::from_env());
    if let Some(p) = project {
        if let Err(e) = srv.open(&p) {
            eprintln!("kiln-mcp: {}", crate::out::errors(&e));
        }
    }
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    match crate::rpc::serve(&mut srv, stdin.lock(), stdout.lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kiln-mcp: {e}");
            ExitCode::FAILURE
        }
    }
}
