//! Python plugins and scripts: one warm subprocess per plugin speaking newline JSON-RPC 2.0 over
//! stdio. The runner is `python/kiln_plugin.py` (embedded, passed with `-c`), which is also the
//! helper module plugins import (`from kiln_plugin import Edits`).
//!
//! Protocol: host -> `{"jsonrpc":"2.0","id":N,"method":"init"|"call","params":{...}}`; runner ->
//! `{"jsonrpc":"2.0","id":N,"result":...}` or `{"jsonrpc":"2.0","id":N,"error":{"code":-32000,
//! "message":"...","data":{"code":"E_PLUGIN","msg":"...","hint":"..."}}}`. The plugin's own
//! stdout is redirected to stderr, so prints never corrupt the channel.
//!
//! Guards: wall-clock timeout then kill (the next call respawns), output line cap, stderr tail
//! kept for crash reports, `RLIMIT_AS` memory cap and an audit hook (no writes, no subprocess,
//! no sockets without `net`, reads only from Python's own paths, the plugin folder and listed
//! assets). The audit hook is a guard rail for honest code, not a security boundary: untrusted
//! code belongs in WASM.
use crate::error::PluginError;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// The runner + helper module source.
pub const KILN_PLUGIN_PY: &str = include_str!("../python/kiln_plugin.py");

const STDERR_TAIL: usize = 4096;

enum Line {
    Data(Vec<u8>),
    TooLong,
    Eof,
}

/// A running Python plugin process.
pub(crate) struct PyProc {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Line>,
    stderr: Arc<Mutex<VecDeque<u8>>>,
    next: u64,
    entry: PathBuf,
    mtime: Option<SystemTime>,
    dead: bool,
}

/// Process-level settings.
pub(crate) struct PySpec<'a> {
    pub python: &'a str,
    pub entry: &'a Path,
    pub memory_mb: u64,
    pub net: bool,
    pub out_cap: usize,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn reader(mut r: impl Read + Send + 'static, cap: usize) -> Receiver<Line> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("kiln-plugin-py-out".into())
        .spawn(move || {
            let mut br = BufReader::with_capacity(64 << 10, &mut r);
            loop {
                let mut buf = vec![];
                let n: usize = (&mut br)
                    .take(cap as u64 + 1)
                    .read_until(b'\n', &mut buf)
                    .unwrap_or_default();
                if n == 0 {
                    let _ = tx.send(Line::Eof);
                    return;
                }
                if buf.last() != Some(&b'\n') && buf.len() > cap {
                    let _ = tx.send(Line::TooLong);
                    return;
                }
                if tx.send(Line::Data(buf)).is_err() {
                    return;
                }
            }
        })
        .expect("spawn reader");
    rx
}

impl PyProc {
    /// Spawn the runner and initialise it with the plugin entry. Waits up to `timeout` for ready.
    pub(crate) fn spawn(spec: &PySpec, timeout: Duration) -> Result<PyProc, PluginError> {
        let mut child = Command::new(spec.python)
            .args(["-I", "-c", KILN_PLUGIN_PY, "serve"])
            .current_dir(spec.entry.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                PluginError::new(
                    "E_LOAD",
                    format!("cannot start {}: {e}", spec.python),
                    "install python3 or set KILN_PYTHON to an interpreter",
                )
            })?;
        let stdin = child.stdin.take().unwrap();
        let rx = reader(child.stdout.take().unwrap(), spec.out_cap);
        let stderr = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_TAIL)));
        {
            let tail = stderr.clone();
            let mut err = child.stderr.take().unwrap();
            std::thread::Builder::new()
                .name("kiln-plugin-py-err".into())
                .spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = err.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let mut t = tail.lock().unwrap();
                        t.extend(&buf[..n]);
                        let over = t.len().saturating_sub(STDERR_TAIL);
                        t.drain(..over);
                    }
                })
                .expect("spawn stderr reader");
        }
        let mut p = PyProc {
            child,
            stdin,
            rx,
            stderr,
            next: 0,
            entry: spec.entry.to_path_buf(),
            mtime: mtime(spec.entry),
            dead: false,
        };
        let init = json!({
            "entry": spec.entry,
            "memory_mb": spec.memory_mb,
            "net": spec.net,
        });
        p.request("init", init, timeout, spec.memory_mb)?;
        Ok(p)
    }

    /// Process gone or plugin file changed: respawn before the next call.
    pub(crate) fn stale(&mut self) -> bool {
        if self.dead || mtime(&self.entry) != self.mtime {
            return true;
        }
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    fn tail(&self) -> String {
        let t = self.stderr.lock().unwrap();
        let s = String::from_utf8_lossy(t.make_contiguous_copy().as_slice()).into_owned();
        let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
        let n = lines.len();
        lines[n.saturating_sub(3)..].join(" | ")
    }

    fn kill(&mut self) {
        self.dead = true;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// One JSON-RPC request; returns the `result` value.
    pub(crate) fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        memory_mb: u64,
    ) -> Result<Value, PluginError> {
        self.next += 1;
        let id = self.next;
        let mut msg =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .map_err(|e| PluginError::new("E_IO", format!("encode request: {e}"), ""))?;
        msg.push(b'\n');
        if self
            .stdin
            .write_all(&msg)
            .and_then(|_| self.stdin.flush())
            .is_err()
        {
            return Err(self.crashed("writing the request"));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Line::Data(b)) => {
                    let v: Value = match serde_json::from_slice(&b) {
                        Ok(v) => v,
                        Err(_) => continue, // not ours (should not happen: stdout is redirected)
                    };
                    if v.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if let Some(e) = v.get("error") {
                        let d = e.get("data").cloned().unwrap_or(Value::Null);
                        let s =
                            |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                        let code = match s("code").as_str() {
                            "E_MEMORY" => "E_MEMORY",
                            "E_ARG" => "E_ARG",
                            "E_SEL" => "E_SEL",
                            "E_ASSET" => "E_ASSET",
                            "E_LOAD" => "E_LOAD",
                            "E_NOT_FOUND" => "E_NOT_FOUND",
                            "E_CAP" => "E_CAP",
                            "E_OUTPUT" => "E_OUTPUT",
                            _ => "E_PLUGIN",
                        };
                        let mut msg = s("msg");
                        if msg.is_empty() {
                            msg = e
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("error")
                                .to_string();
                        }
                        if code == "E_MEMORY" {
                            msg = format!("{msg} (limit {memory_mb} MB)");
                        }
                        return Err(PluginError::new(code, msg, s("hint")));
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
                Ok(Line::TooLong) => {
                    self.kill();
                    return Err(PluginError::new(
                        "E_OUTPUT",
                        "plugin output line over the cap; process killed",
                        "return fewer edits per call",
                    ));
                }
                Ok(Line::Eof) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.crashed(&format!("'{method}'")));
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.kill();
                    return Err(PluginError::new(
                        "E_TIMEOUT",
                        format!("python plugin ran past its {} ms timeout in '{method}'; process killed", timeout.as_millis()),
                        "make the operator faster or raise [limits] timeout_ms",
                    ));
                }
            }
        }
    }

    fn crashed(&mut self, during: &str) -> PluginError {
        let status = self.child.wait_timeout_ms(500);
        self.dead = true;
        let tail = self.tail();
        PluginError::new(
            "E_CRASH",
            format!(
                "python plugin exited during {during} ({}){}",
                status,
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(": {tail}")
                }
            ),
            "fix the error above; the next call restarts the process",
        )
    }
}

impl Drop for PyProc {
    fn drop(&mut self) {
        if !self.dead {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

trait ContiguousCopy {
    fn make_contiguous_copy(&self) -> Vec<u8>;
}

impl ContiguousCopy for VecDeque<u8> {
    fn make_contiguous_copy(&self) -> Vec<u8> {
        self.iter().copied().collect()
    }
}

trait WaitTimeout {
    fn wait_timeout_ms(&mut self, ms: u64) -> String;
}

impl WaitTimeout for Child {
    /// Exit status as text, killing the child if it has not exited after `ms`.
    fn wait_timeout_ms(&mut self, ms: u64) -> String {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            match self.try_wait() {
                Ok(Some(s)) => {
                    return match s.code() {
                        Some(c) => format!("exit {c}"),
                        None => format!("{s}"),
                    }
                }
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = self.kill();
                    let _ = self.wait();
                    return "killed".into();
                }
            }
        }
    }
}
