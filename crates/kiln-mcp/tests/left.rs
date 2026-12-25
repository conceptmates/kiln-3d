//! `kiln mcp` ends when its client is gone, also when that happens in the middle of a call.
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SCENE: &str = "kiln 1\nscene a\nmesh c cube\nobj B mesh=c\ncam C pos=0,-5,1 rot=80,0,0\ntimeline fps=24 frames=1..9\n";

fn call(id: u32, tool: &str, args: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}"#) + "\n"
}

/// A server with the scene open whose pictures take `ms` each.
fn start(name: &str, ms: u32) -> (Child, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!("kiln-left-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.kiln"), SCENE).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"));
    c.current_dir(&d).env("KILN_HOME", d.join("home")).env("KILN_MCP_BACKEND", "stub").env("KILN_MCP_STUB_MS", ms.to_string());
    c.env_remove("KILN_MCP_LOCKS").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut c = c.spawn().unwrap();
    c.stdin.as_mut().unwrap().write_all(call(1, "scene", r#"{"open":"a.kiln"}"#).as_bytes()).unwrap();
    (c, d)
}

/// The client asks for `calls` with pictures that take minutes, and is gone two seconds later.
fn left_in(name: &str, calls: &str) {
    let (mut c, d) = start(name, 400_000);
    let mut out = BufReader::new(c.stdout.take().unwrap());
    let mut l = String::new();
    out.read_line(&mut l).unwrap();
    c.stdin.as_mut().unwrap().write_all(calls.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert!(c.try_wait().unwrap().is_none(), "{name}: it should still be at work; {l}");
    drop((c.stdin.take(), out));
    let t = Instant::now();
    // a render that runs gets 10 s
    while c.try_wait().unwrap().is_none() {
        if t.elapsed() > Duration::from_secs(20) {
            c.kill().unwrap();
            c.wait().unwrap();
            panic!("{name}: still there 20 s after its client");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn it_ends_with_its_client_in_the_middle_of_a_call() {
    let film = call(2, "render", r#"{"mode":"pt","frames":"1..9"}"#);
    let wait = film + &call(3, "wait", r#"{"timeout":600}"#);
    let picture = call(2, "render", r#"{"mode":"fast","frames":"1","inline":true}"#);
    std::thread::scope(|s| {
        s.spawn(|| left_in("wait", &wait));
        s.spawn(|| left_in("picture", &picture));
    });
}

/// `printf .. | kiln mcp`: stdin is closed long before the last answer, and somebody reads them all.
#[test]
fn a_closed_stdin_still_gets_every_answer() {
    let (mut c, d) = start("asked", 700);
    let calls = call(2, "render", r#"{"mode":"pt","frames":"1..3"}"#) + &call(3, "wait", r#"{"timeout":60}"#);
    c.stdin.take().unwrap().write_all(calls.as_bytes()).unwrap();
    let mut all = String::new();
    c.stdout.take().unwrap().read_to_string(&mut all).unwrap();
    assert!(c.wait().unwrap().success());
    for id in 1..=3 {
        assert!(all.contains(&format!("\"id\":{id},")), "no answer to {id}: {all}");
    }
    std::fs::remove_dir_all(d).unwrap();
}
