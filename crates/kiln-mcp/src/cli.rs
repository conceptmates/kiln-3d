//! The `kiln-mcp` / `kiln mcp` entry: `[--project scene.kiln|scene.glb]`, then the stdio MCP server
//! (stdout is protocol, logs go to stderr). `KILN_MCP_BACKEND=stub` selects the test backends.
use serde_json::Map;
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

/// Usage line.
pub const USAGE: &str =
    "usage: kiln mcp | kiln-mcp [--project scene.kiln|scene.glb]   (stdio MCP server)";

const EDIT: &str = "usage: kiln edit <scene.kiln> '<lines>' [check=fast|blender] [frames=1,48]
  the MCP tool `edit` from a shell: same lines, same reply. Lines end with a new line or ;, several arguments are several
  lines, - or nothing reads them from standard input. A new file name starts a scene. kiln edit a.kiln undo takes back the
  last edit made here. With a mistake nothing goes in and the list is held: kiln edit a.kiln 'fix 3: <the line put right>'.
  kiln edit a.kiln 'add part=table name=Desk at=2,2,0; light Key aim=Desk'";

const INSPECT: &str = "usage: kiln inspect <scene.kiln> [what=]<topic>[,..] [sel=<names>] [frame=N] ...
  the MCP tool `inspect` from a shell; changes nothing. kiln inspect what=help lists the topics and keys.
  kiln inspect a.kiln what=frame,contacts sel=Hero frame=48";

/// `kiln edit <scene.kiln> '<lines>'`: the `edit` tool for agents without MCP, and for people. The reply goes to stdout,
/// an edit that did not go in to stderr, with exit code 1. A list with a mistake is held for the next call (`fix N: ..`).
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_mcp::cli::edit(vec![]), ExitCode::from(2));
/// ```
pub fn edit(args: Vec<String>) -> ExitCode {
    let mut args = args.into_iter();
    let file = match args.next() {
        Some(f) if !f.starts_with('-') => f,
        f => return usage(EDIT, f),
    };
    let (mut lines, mut a) = (vec![], Map::new());
    while let Some(x) = args.next() {
        let word = x.strip_prefix("--").unwrap_or(&x);
        let (k, v) = word
            .split_once('=')
            .map_or((word, None), |(k, v)| (k, Some(v)));
        match k {
            "check" | "frames" => match v.map(String::from).or_else(|| args.next()) {
                // the picture is in a file either way
                Some(v) if v == "image" => a.insert(k.into(), "fast".into()),
                Some(v) => a.insert(k.into(), v.into()),
                None => return usage(EDIT, None),
            },
            "help" | "h" | "-h" if lines.is_empty() => return usage(EDIT, Some("-h".into())),
            _ if x.starts_with("--") => {
                eprintln!("kiln edit: unknown option {x}\n{EDIT}");
                return ExitCode::from(2);
            }
            _ => {
                if x != "-" {
                    lines.push(x.clone());
                }
                None
            }
        };
    }
    if lines.is_empty() {
        let mut t = String::new();
        let mut i = std::io::stdin();
        if i.is_terminal() || i.read_to_string(&mut t).is_err() || t.trim().is_empty() {
            return usage(EDIT, None);
        }
        lines.push(t);
    }
    a.insert("kiln".into(), lines.join("\n").into());
    let new = !Path::new(&file).exists();
    let mut srv = shell();
    match srv.open(&file) {
        Ok(note) if new => println!("{file}{note}"),
        Ok(_) => {}
        Err(e) => return refused(&crate::out::errors(&e)),
    }
    let r = srv.call("edit", &a.into());
    srv.keep_tries();
    answer(r)
}

/// `kiln inspect <scene.kiln> what=<topic>`: the `inspect` tool from a shell. Without a file only `what=help`.
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_mcp::cli::inspect(vec!["what=help".into(), "sel=light".into()]), ExitCode::SUCCESS);
/// assert_eq!(kiln_mcp::cli::inspect(vec!["not-there.kiln".into(), "tree".into()]), ExitCode::FAILURE);
/// ```
pub fn inspect(args: Vec<String>) -> ExitCode {
    let mut args = args.into_iter().peekable();
    let is_file = |x: &String| {
        Path::new(x).exists() || !(x.contains('=') || x.starts_with('-') || x == "help")
    };
    let file = args.next_if(is_file);
    let mut a = Map::new();
    while let Some(x) = args.next() {
        let word = x.trim_start_matches("--");
        match word.split_once('=') {
            Some((k, v)) => a.insert(k.into(), v.into()),
            None if matches!(x.as_str(), "--help" | "-h") => return usage(INSPECT, Some(x)),
            None if x.starts_with("--") => match args.next() {
                Some(v) => a.insert(word.into(), v.into()),
                None => return usage(INSPECT, None),
            },
            // `kiln inspect a.kiln bbox Hero`
            None if !a.contains_key("what") => a.insert("what".into(), x.into()),
            None if !a.contains_key("sel") => a.insert("sel".into(), x.into()),
            None => return usage(INSPECT, None),
        };
    }
    let help = a.get("what").is_some_and(|w| w == "help");
    let mut srv = shell();
    match file {
        Some(f) => {
            if let Some(no) = missing(&f) {
                return refused(&no);
            }
            if let Err(e) = srv.open(&f) {
                return refused(&crate::out::errors(&e));
            }
        }
        None if help => {}
        None => return usage(INSPECT, None),
    }
    answer(srv.call("inspect", &a.into()))
}

fn shell() -> crate::Server {
    #[cfg(feature = "plugins")]
    kiln_plugin::particles::register();
    crate::first::search_path();
    let mut c = crate::Config::from_env();
    c.shell = true;
    // nobody asks a second time: the next call is a new process
    c.sim_wait = Duration::from_secs(600);
    crate::Server::new(c)
}

/// `kiln render` drew the scene: the next `kiln edit` counts what changed from here.
pub fn seen(scene: &Path) {
    if let Some(f) = crate::tools::unseen_file(scene) {
        let _ = std::fs::remove_file(f);
    }
}

/// One line about a list of lines that waits for its corrections, and is in no picture.
///
/// ```
/// assert_eq!(kiln_mcp::cli::held("nothing/there.kiln".as_ref()), None);
/// ```
pub fn held(scene: &Path) -> Option<String> {
    crate::held::note(scene)
}

fn answer((text, wrong): (String, bool)) -> ExitCode {
    if wrong {
        return refused(&text);
    }
    println!("{text}");
    ExitCode::SUCCESS
}

/// What `kiln render` and `kiln inspect` say to a scene file that is not there, with the scenes beside it. `open` would start
/// an empty scene of that name, and a mistyped name would come back as a finished picture of nothing.
pub fn missing(file: &str) -> Option<String> {
    let path = Path::new(file);
    // an editor that saves takes the file away for a moment
    if path.exists() || !matches!(crate::filetext::settled(path, ""), Ok(None)) {
        return None;
    }
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let names = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let mut there: Vec<String> = names.filter(|n| n.ends_with(".kiln")).collect();
    there.sort();
    let more = there.len().saturating_sub(8);
    there.truncate(8);
    let hint = match (there.is_empty(), more) {
        (true, _) => "hint: kiln edit <new name> '<lines>' starts a scene".to_string(),
        (_, 0) => format!("here: {}", there.join(", ")),
        (_, n) => format!("here: {} and {n} more", there.join(", ")),
    };
    Some(format!("E_OPEN {file}: there is no such file; {hint}"))
}

fn refused(text: &str) -> ExitCode {
    eprintln!("{text}");
    ExitCode::FAILURE
}

/// The usage: asked for with `-h` on stdout, else an error.
fn usage(text: &str, asked: Option<String>) -> ExitCode {
    if asked.is_some_and(|a| a == "-h" || a == "--help") {
        println!("{text}");
        return ExitCode::SUCCESS;
    }
    eprintln!("{text}");
    ExitCode::from(2)
}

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
    crate::first::search_path();
    let mut srv = crate::Server::new(crate::Config::from_env());
    if let Some(p) = project {
        if let Err(e) = srv.open(&p) {
            eprintln!("kiln-mcp: {}", crate::out::errors(&e));
        }
    }
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    crate::client::watch();
    let r = crate::rpc::serve(&mut srv, stdin.lock(), stdout);
    crate::client::served();
    if let Err(e) = &r {
        eprintln!("kiln-mcp: {e}");
    }
    crate::jobs::end(srv.leave(), r.is_err().into())
}
