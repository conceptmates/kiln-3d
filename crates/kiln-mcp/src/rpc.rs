//! MCP over stdio: newline-delimited JSON-RPC 2.0.
use crate::tools::{Pending, Server, INSTRUCTIONS, NAMES, TOOLS_JSON};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Protocol versions this server speaks, newest first.
pub const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn err(id: &Value, code: i64, msg: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}).to_string()
}

/// The answer to a tool call: its text and the pictures it made.
fn reply(id: &Value, srv: &mut Server, call: impl FnOnce(&mut Server) -> (String, bool)) -> String {
    let (text, is_error) = call(srv);
    let mut content = vec![json!({"type": "text", "text": text})];
    for j in srv.take_images() {
        content.push(
            json!({"type": "image", "data": crate::preview::base64(&j), "mimeType": "image/jpeg"}),
        );
    }
    ok(id, json!({"content": content, "isError": is_error}))
}

/// Handle one message; `None` for notifications and client responses.
///
/// ```
/// let mut s = kiln_mcp::Server::new(kiln_mcp::Config::stub(".".into(), 0));
/// let r = kiln_mcp::rpc::handle(&mut s, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).unwrap();
/// let v: serde_json::Value = serde_json::from_str(&r).unwrap();
/// assert_eq!((v["id"].as_i64(), v["result"].as_object().map(|o| o.len())), (Some(1), Some(0)));
/// assert!(kiln_mcp::rpc::handle(&mut s, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
/// ```
pub fn handle(srv: &mut Server, line: &str) -> Option<String> {
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Some(err(&Value::Null, -32700, &format!("parse error: {e}"))),
    };
    if v.is_array() {
        return Some(err(&Value::Null, -32600, "batches are not supported"));
    }
    let Some(method) = v.get("method").and_then(|m| m.as_str()) else {
        // a response to a server request (none are sent) or garbage
        return match v.get("id") {
            Some(id) if v.get("result").is_none() && v.get("error").is_none() => {
                Some(err(id, -32600, "invalid request"))
            }
            _ => None,
        };
    };
    let id = v.get("id")?.clone();
    let params = v.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(|p| p.as_str())
                .unwrap_or(PROTOCOLS[0]);
            let ver = if PROTOCOLS.contains(&asked) {
                asked
            } else {
                PROTOCOLS[0]
            };
            ok(
                &id,
                json!({
                    "protocolVersion": ver,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "kiln", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => ok(&id, json!({})),
        "tools/list" => format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{}}}"#,
            serde_json::to_string(&id).unwrap_or_else(|_| "null".into()),
            TOOLS_JSON
        ),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if !NAMES.contains(&name) {
                return Some(err(&id, -32602, &format!("unknown tool '{name}'")));
            }
            let a = params.get("arguments").cloned().unwrap_or(Value::Null);
            reply(&id, srv, |s| s.call(name, &a))
        }
        "resources/list" => ok(&id, json!({"resources": []})),
        "resources/templates/list" => ok(&id, json!({"resourceTemplates": []})),
        "prompts/list" => ok(&id, json!({"prompts": []})),
        _ => err(&id, -32601, &format!("method not found: {method}")),
    })
}

/// How often a waiting call looks at its jobs, and how often it may report progress.
const LOOK: Duration = Duration::from_millis(500);
const REPORT: Duration = Duration::from_secs(2);

/// A `wait` or `render wait=true` that is answered later, while the next lines are already served.
struct Later {
    id: Value,
    /// The client's token for progress reports.
    token: Option<Value>,
    pending: Pending,
    /// The client gave up on the answer (the jobs go on).
    off: Arc<AtomicBool>,
}

fn send(w: &Mutex<impl Write>, line: &str) -> std::io::Result<()> {
    let mut w = w.lock().unwrap_or_else(|e| e.into_inner());
    w.write_all(line.as_bytes())?;
    w.write_all(b"\n")?;
    w.flush()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Wait for the jobs of `p` or until `off`. `tell(progress, total, line)` hears at once that they run, then at most once
/// in `every` when more frames are done, and at once when the first picture waits for the graphics driver. The progress
/// only grows.
pub(crate) fn watch(
    jobs: &crate::jobs::Jobs,
    p: &Pending,
    every: Duration,
    off: &dyn Fn() -> bool,
    tell: &mut dyn FnMut(f64, usize, &str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let end = Instant::now() + p.timeout;
    let (mut said, mut at) = (-1.0, Instant::now());
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let js = jobs.wait(&p.ids, left.min(LOOK));
        if off() || left.is_zero() || js.iter().all(|j| j.finished()) {
            return Ok(());
        }
        let wait = crate::jobs::preparing().is_some();
        let done = js.iter().map(|j| j.done).sum::<usize>() as f64 + if wait { 0.5 } else { 0.0 };
        if done > said && (said < 0.0 || wait || at.elapsed() >= every) {
            let line = js.iter().find(|j| !j.finished()).map(|j| j.line());
            tell(
                done,
                js.iter().map(|j| j.total).sum(),
                &line.unwrap_or_default(),
            )?;
            (said, at) = (done, Instant::now());
        }
    }
}

/// Wait for the jobs of `l` without holding the server, report progress, then answer.
fn answer(l: Later, srv: &Mutex<&mut Server>, w: &Mutex<impl Write>) -> std::io::Result<()> {
    let jobs = lock(srv).jobs.clone();
    let off = || l.off.load(Ordering::Relaxed) || crate::client::gone();
    watch(&jobs, &l.pending, REPORT, &off, &mut |done, total, text| {
        let Some(t) = &l.token else { return Ok(()) };
        let done = if done.fract() == 0.0 {
            json!(done as u64)
        } else {
            json!(done)
        };
        let p = json!({"progressToken": t, "progress": done, "total": total, "message": text});
        send(
            w,
            &json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": p}).to_string(),
        )
    })?;
    if off() {
        return Ok(());
    }
    let r = reply(&l.id, &mut lock(srv), |s| s.finish(&l.pending));
    send(w, &r)
}

/// Serve until stdin closes or nobody reads the answers any more. Calls that wait for jobs do not hold up the ones after them.
pub fn serve(srv: &mut Server, r: impl BufRead, w: impl Write + Send) -> std::io::Result<()> {
    let (srv, w) = (Mutex::new(srv), Mutex::new(w));
    let mut open: Vec<(Value, Arc<AtomicBool>)> = vec![];
    std::thread::scope(|sc| {
        for line in r.lines() {
            let line = line?;
            if crate::client::gone() {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(&line).unwrap_or_default();
            if v["method"] == "notifications/cancelled" {
                open.iter()
                    .filter(|o| o.0 == v["params"]["requestId"])
                    .for_each(|o| o.1.store(true, Ordering::Relaxed));
                continue;
            }
            let (resp, pending) = {
                let mut s = lock(&srv);
                crate::tools::SERVES.set(true);
                s.defer = true;
                let resp = handle(&mut s, &line);
                s.defer = false;
                crate::tools::SERVES.set(false);
                (resp, s.pending.take())
            };
            if let Some(pending) = pending {
                open.retain(|o| Arc::strong_count(&o.1) > 1);
                let off = Arc::new(AtomicBool::new(false));
                open.push((v["id"].clone(), off.clone()));
                let token = v["params"]["_meta"].get("progressToken").cloned();
                let l = Later {
                    id: v["id"].clone(),
                    token,
                    pending,
                    off,
                };
                let (srv, w) = (&srv, &w);
                sc.spawn(move || answer(l, srv, w));
            } else if let Some(resp) = resp {
                send(&w, &resp)?;
            }
        }
        Ok(())
    })
}
