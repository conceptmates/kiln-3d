//! MCP over stdio: newline-delimited JSON-RPC 2.0.
use crate::tools::{Server, INSTRUCTIONS, NAMES, TOOLS_JSON};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Protocol versions this server speaks, newest first.
pub const PROTOCOLS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn err(id: &Value, code: i64, msg: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}).to_string()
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
            let (text, is_error) = srv.call(name, &a);
            let mut content = vec![json!({"type": "text", "text": text})];
            for j in srv.take_images() {
                content.push(json!({"type": "image", "data": crate::preview::base64(&j), "mimeType": "image/jpeg"}));
            }
            ok(&id, json!({"content": content, "isError": is_error}))
        }
        "resources/list" => ok(&id, json!({"resources": []})),
        "resources/templates/list" => ok(&id, json!({"resourceTemplates": []})),
        "prompts/list" => ok(&id, json!({"prompts": []})),
        _ => err(&id, -32601, &format!("method not found: {method}")),
    })
}

/// Serve until stdin closes.
pub fn serve(srv: &mut Server, r: impl BufRead, mut w: impl Write) -> std::io::Result<()> {
    for line in r.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle(srv, &line) {
            w.write_all(resp.as_bytes())?;
            w.write_all(b"\n")?;
            w.flush()?;
        }
    }
    Ok(())
}
