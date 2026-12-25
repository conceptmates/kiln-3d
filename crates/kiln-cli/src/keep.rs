//! `kiln render --keep`: a program that stays after the render and holds the loaded scene, so that the next render of it
//! does not load it again. Only on request; it runs the same code as a render without it, on the caller's own terminal
//! (the two outputs are handed over with the job), in the caller's folder and with the caller's settings.
//!
//! One for each `$KILN_HOME` (`keep.lock`), behind a socket only the user can open (`keep.sock`). It ends when it was idle
//! long enough, when `kiln` itself changed, when the card or the machine runs out of memory, on `kiln keep stop`, and when
//! another Kiln program opens the card ([`kiln_io::keep::let_go`]).
//!
//! What goes over the socket. To the keeper: `go\n`, `state\n`, or `f` with two outputs, then a line of JSON ([`Ask`]). Back:
//! `busy` (render yourself), `begin`, `exit N`; the line ends without `begin` when the keeper went away: start another one.
use crate::render;
use kiln_mcp::jobs::Jobs;
use kiln_mcp::tools::Kept;
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, SendAncillaryBuffer, SendAncillaryMessage};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, IoSlice, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: kiln keep          what `kiln render --keep` left loaded: scene, memory, idle since
       kiln keep stop     let go of it";

/// Free memory of the card below which the keeper lets go, MB.
const LOW: u64 = 512;

/// Settings that can change a picture or a reply: a keeper that was started with others is no use.
const SETTINGS: [&str; 18] = [
    "KILN_", "JOLTEON_", "VK_", "MTL_", "METAL_", "MVK_", "__GL", "__NV", "NVIDIA_", "CUDA_", "DRI_", "MESA_", "WGPU_",
    "RUST_", "RAYON_", "LD_", "DYLD_", "LC_",
];
const NAMES: [&str; 9] = ["HOME", "PATH", "TMPDIR", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR", "DISPLAY", "WAYLAND_DISPLAY", "LANG", "TZ"];

/// One job as it is sent.
struct Ask {
    args: Vec<String>,
    scene: PathBuf,
    cwd: PathBuf,
    idle: Duration,
    umask: u32,
    /// The `kiln` that asks, and its settings.
    who: String,
}

/// The program file and the settings: the keeper must have the same.
fn who() -> String {
    let mut v: Vec<String> = std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
        .filter(|(k, _)| k != "KILN_KEEP" && (SETTINGS.iter().any(|s| k.starts_with(s)) || NAMES.contains(&k.as_str())))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    v.sort();
    format!("{}\n{}", program(), v.join("\n"))
}

/// The program file: another one after an update.
fn program() -> String {
    let Ok(p) = std::env::current_exe() else { return String::new() };
    // one program, however it was called
    let p = std::fs::canonicalize(&p).unwrap_or(p);
    let m = std::fs::metadata(&p).map(|m| (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()));
    format!("{} {:?}", p.display(), m.ok())
}

impl Ask {
    fn json(&self) -> Value {
        json!({"args": self.args, "scene": self.scene, "cwd": self.cwd, "idle": self.idle.as_secs_f64(), "umask": self.umask, "who": self.who})
    }

    fn read(t: &str) -> Option<Ask> {
        let v: Value = serde_json::from_str(t).ok()?;
        let s = |k: &str| Some(v.get(k)?.as_str()?.to_string());
        let args = v.get("args")?.as_array()?.iter().map(|x| Some(x.as_str()?.to_string()));
        Some(Ask {
            args: args.collect::<Option<_>>()?,
            scene: s("scene")?.into(),
            cwd: s("cwd")?.into(),
            idle: Duration::try_from_secs_f64(v.get("idle")?.as_f64()?).ok()?,
            umask: v.get("umask")?.as_u64()? as u32,
            who: s("who")?,
        })
    }
}

/// `5m`, `90s`, `1h`, `300` (seconds).
fn time(t: &str) -> Option<Duration> {
    let (n, unit) = match t.trim() {
        t if t.ends_with('h') => (&t[..t.len() - 1], 3600.0),
        t if t.ends_with('m') => (&t[..t.len() - 1], 60.0),
        t if t.ends_with('s') => (&t[..t.len() - 1], 1.0),
        t => (t, 1.0),
    };
    let s = n.trim().parse::<f64>().ok().filter(|n| *n > 0.0 && *n <= 1e6)? * unit;
    Duration::try_from_secs_f64(s).ok()
}

/// Takes `--keep` / `--keep=10m` out of the arguments of `kiln render`: how long the scene is to stay loaded, if at all.
/// `env` is `KILN_KEEP` (`0` or `off`: no).
pub fn asked(raw: &[String], env: Option<&str>) -> Result<(Vec<String>, Option<Duration>), String> {
    let bad = |t: &str| format!("keep {t}: a time like 5m, 90s or 1h");
    let mut idle = match env.map(str::trim) {
        None | Some("" | "0" | "off") => None,
        Some(t) => Some(time(t).ok_or_else(|| bad(t))?),
    };
    let mut rest = vec![];
    for a in raw {
        match a.strip_prefix("--keep") {
            Some("") => idle = idle.or(Some(Duration::from_secs(300))),
            Some(t) if t.starts_with('=') => idle = Some(time(&t[1..]).ok_or_else(|| bad(&t[1..]))?),
            _ => rest.push(a.clone()),
        }
    }
    Ok((rest, idle))
}

fn connect() -> Option<UnixStream> {
    UnixStream::connect(kiln_io::keep::socket()?).ok()
}

/// Starts the keeper and waits until it listens.
fn start() -> Option<UnixStream> {
    let null = Stdio::null;
    let exe = std::env::current_exe().ok()?;
    let mut child = Command::new(exe).args(["keep", "run"]).stdin(null()).stdout(null()).stderr(null()).current_dir("/").spawn().ok()?;
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        if let Some(c) = connect() {
            return Some(c);
        }
        // it cannot listen here (a folder that is read only, a path too long for a socket)
        if child.try_wait().ok()?.is_some() {
            return connect();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Gives the outputs of this program and the job to the keeper.
fn send(c: &mut UnixStream, ask: &Ask) -> std::io::Result<()> {
    let (out, err) = (std::io::stdout(), std::io::stderr());
    let fds = [out.as_fd(), err.as_fd()];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut anc = SendAncillaryBuffer::new(&mut space);
    anc.push(SendAncillaryMessage::ScmRights(&fds));
    rustix::net::sendmsg(&*c, &[IoSlice::new(b"f")], &mut anc, rustix::net::SendFlags::empty())?;
    c.write_all(format!("{}\n", ask.json()).as_bytes())
}

/// Has the keeper do the render `args` of `scene`: its exit code, or `None` when this program has to do it.
pub fn ask(args: &[String], scene: &Path, cwd: &Path, idle: Duration) -> Option<u8> {
    let umask = rustix::process::umask(rustix::fs::Mode::empty());
    rustix::process::umask(umask);
    let ask = Ask {
        args: args.to_vec(),
        // a file that is not there: the error comes from here
        scene: std::fs::canonicalize(cwd.join(scene)).ok()?,
        cwd: cwd.into(),
        idle,
        umask: umask.bits() as u32,
        who: who(),
    };
    // the second time: after one that went away
    for _ in 0..2 {
        let mut c = connect().or_else(start)?;
        if send(&mut c, &ask).is_err() {
            continue;
        }
        let mut begun = false;
        for l in BufReader::new(c).lines().map_while(Result::ok) {
            match l.as_str() {
                "begin" => begun = true,
                "busy" => {
                    kiln_io::keep::beside();
                    return None;
                }
                l => {
                    if let Some(n) = l.strip_prefix("exit ").and_then(|n| n.parse().ok()) {
                        return Some(n);
                    }
                }
            }
        }
        if begun {
            eprintln!("the program that kept the scene ended: rendering without it");
            return None;
        }
    }
    None
}

/// Once for each scene: a load of `secs` that `--keep` would have saved the next render.
pub fn hint(scene: &Path, secs: f64) {
    use std::hash::{Hash, Hasher};
    let (Some(home), Ok(scene)) = (kiln_io::keep::home(), std::fs::canonicalize(scene)) else { return };
    if secs < 3.0 {
        return;
    }
    let mut h = std::hash::DefaultHasher::new();
    scene.hash(&mut h);
    let (file, me) = (home.join("keep.told"), format!("{:016x}", h.finish()));
    let told = std::fs::read_to_string(&file).unwrap_or_default();
    if told.lines().any(|l| l == me) {
        return;
    }
    eprintln!("loading took {secs:.0} s: with --keep the scene stays loaded for the next render (kiln keep says what is held)");
    let skip = told.lines().count().saturating_sub(199);
    let t: String = told.lines().skip(skip).chain([me.as_str()]).map(|l| format!("{l}\n")).collect();
    let _ = std::fs::create_dir_all(home);
    let _ = std::fs::write(file, t);
}

/// `kiln keep [stop]`.
pub fn run(raw: &[String]) -> ExitCode {
    let raw: Vec<&str> = raw.iter().map(String::as_str).collect();
    let say = |what: &[u8]| {
        let mut c = connect()?;
        c.write_all(what).ok()?;
        let mut t = String::new();
        c.read_to_string(&mut t).ok()?;
        Some(t)
    };
    match raw[..] {
        [] => println!("{}", say(b"state\n").filter(|t| !t.is_empty()).unwrap_or("keeping nothing".into()).trim_end()),
        ["stop"] => match say(b"go\n") {
            None => println!("keeping nothing"),
            Some(t) if t.is_empty() => println!("let go"),
            Some(_) => println!("lets go after the render it is at"),
        },
        ["run"] => serve(),
        ["-h" | "--help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

/// What the keeper and its listeners share.
struct State {
    /// Whom it works for: the first caller's program and settings.
    who: Option<String>,
    scene: Option<PathBuf>,
    /// Renders at work and in the queue.
    busy: usize,
    /// No more work: it ends as soon as nothing is left to do.
    leave: bool,
    since: Instant,
    idle: Duration,
    jobs: Option<Arc<Jobs>>,
}

enum Msg {
    Job(UnixStream, Vec<OwnedFd>, Box<Ask>),
    Look,
}

type Shared = Arc<Mutex<State>>;

fn lock(s: &Shared) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Files of the caller's shell came along (a lock of a job queue, a pipe somebody waits for): not ours to hold.
fn close_inherited() {
    let Ok(d) = std::fs::read_dir("/dev/fd") else { return };
    let all: Vec<i32> = d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    for fd in all.into_iter().filter(|fd| *fd > 2) {
        // SAFETY: called before this program has opened anything of its own
        unsafe {
            // the folder just read stands in its own list and is closed already: a debug build of rustix panics at that
            if rustix::io::fcntl_getfd(BorrowedFd::borrow_raw(fd)).is_ok() {
                rustix::io::close(fd);
            }
        }
    }
}

/// The one keeper of this user, or nothing: another one has the lock and listens.
fn listen() -> Option<(std::fs::File, UnixListener, PathBuf)> {
    let p = kiln_io::keep::socket()?;
    std::fs::create_dir_all(p.parent()?).ok()?;
    let f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(p.with_extension("lock")).ok()?;
    let end = Instant::now() + Duration::from_secs(12);
    // the one before may still be on its way out
    while f.try_lock().is_err() {
        if Instant::now() > end || connect().is_some() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = std::fs::remove_file(&p);
    rustix::process::umask(rustix::fs::Mode::from_bits_retain(0o177));
    let l = UnixListener::bind(&p).ok()?;
    Some((f, l, p))
}

/// `kiln keep run`: the keeper.
fn serve() {
    close_inherited();
    // Ctrl-C and the end of the terminal are for the caller only
    let _ = rustix::process::setsid();
    let me = program();
    let Some((_one, l, path)) = listen() else { return };
    kiln_io::keep::beside();
    let state: Shared = Arc::new(Mutex::new(State {
        who: None,
        scene: None,
        busy: 0,
        leave: false,
        since: Instant::now(),
        // nobody came: whoever started it is gone
        idle: Duration::from_secs(20),
        jobs: None,
    }));
    let (tx, rx) = channel();
    let (s, p) = (state.clone(), me.clone());
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let (s, p, tx) = (s.clone(), p.clone(), tx.clone());
            std::thread::spawn(move || answer(c, &s, &p, &tx));
        }
    });
    let mut kept: Option<(PathBuf, Kept)> = None;
    let mut looked = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Msg::Job(c, out, a)) => {
                // one scene at a time: the old one goes first
                let old = kept.take().filter(|k| k.0 == a.scene).map(|k| k.1);
                let new = work(c, &out, &a, old, &state);
                let mut s = lock(&state);
                s.busy -= 1;
                s.since = Instant::now();
                s.leave |= new.is_none();
                kept = new.map(|k| (a.scene, k));
            }
            Ok(Msg::Look) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let mut low = false;
        if looked.elapsed() > Duration::from_secs(5) {
            looked = Instant::now();
            low = low_memory(&state);
        }
        let mut s = lock(&state);
        if s.busy == 0 && (s.leave || low || s.since.elapsed() > s.idle || program() != me) {
            s.leave = true;
            break;
        }
    }
    let _ = std::fs::remove_file(path);
    // the lines that are still open end with the program: the card is free then
    kiln_mcp::jobs::end(kept, 0)
}

/// Somebody else needs the memory more than a scene that may not be asked for again.
fn low_memory(s: &Shared) -> bool {
    let card = lock(s).jobs.as_ref().and_then(|j| j.card());
    if card.and_then(|c| c.free).is_some_and(|f| f < LOW) {
        return true;
    }
    // one memory for the card and the rest: the system says when it runs short (1 fine, 2 warning, 4 critical)
    cfg!(target_os = "macos")
        && Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.memorystatus_vm_pressure_level"])
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().is_ok_and(|n| n > 1))
}

/// One caller.
fn answer(c: UnixStream, state: &Shared, me: &str, tx: &Sender<Msg>) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let mut first = [0u8];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut anc = RecvAncillaryBuffer::new(&mut space);
    let got = rustix::net::recvmsg(&c, &mut [IoSliceMut::new(&mut first)], &mut anc, rustix::net::RecvFlags::empty());
    if got.map_or(0, |r| r.bytes) == 0 {
        return;
    }
    let mut out: Vec<OwnedFd> = vec![];
    for m in anc.drain() {
        if let RecvAncillaryMessage::ScmRights(f) = m {
            out.extend(f);
        }
    }
    for f in &out {
        let _ = rustix::io::fcntl_setfd(f, rustix::io::FdFlags::CLOEXEC);
    }
    let mut line = String::new();
    if BufReader::new(&c).read_line(&mut line).is_err() {
        return;
    }
    let mut s = lock(state);
    // a line that stays open until this program has ended
    let until_gone = |c: UnixStream| {
        std::mem::forget(c);
        let _ = tx.send(Msg::Look);
    };
    match first[0] {
        b's' => {
            let t = told(&s);
            drop(s);
            let _ = (&c).write_all(t.as_bytes());
        }
        b'g' => {
            s.leave = true;
            if s.busy > 0 {
                let _ = (&c).write_all(b"busy\n");
            } else {
                until_gone(c);
            }
        }
        b'f' => {
            let Some(a) = Ask::read(&line).filter(|_| out.len() == 2) else { return };
            let mine = a.who.split('\n').next() == Some(me) && s.who.as_ref().is_none_or(|w| *w == a.who);
            let same = s.scene.as_ref() == Some(&a.scene);
            if s.busy > 0 && (s.leave || !mine || !same) {
                let _ = (&c).write_all(b"busy\n");
            } else if s.leave || !mine {
                s.leave = true;
                until_gone(c);
            } else {
                s.busy += 1;
                (s.who, s.scene, s.idle) = (Some(a.who.clone()), Some(a.scene.clone()), a.idle);
                let _ = tx.send(Msg::Job(c, out, Box::new(a)));
            }
        }
        _ => {}
    }
}

/// `kiln keep`: what is held.
fn told(s: &State) -> String {
    let Some(scene) = &s.scene else { return "keeping nothing\n".into() };
    let card = s.jobs.as_ref().and_then(|j| j.card()).map_or(String::new(), |c| format!("{} MB on the card, ", c.held));
    let span = |d: Duration| match d.as_secs() {
        s if s >= 60 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{s} s"),
    };
    let now = match s.busy {
        0 => format!("idle for {}, ends after {}", span(s.since.elapsed()), span(s.idle)),
        _ => "rendering".into(),
    };
    format!("keeping {}: {card}{} MB of memory, {now}\n", scene.display(), kiln_io::times::memory())
}

/// The outputs of this program from now on.
fn outputs(out: impl AsFd, err: impl AsFd) {
    let _ = std::io::stdout().flush();
    let _ = rustix::stdio::dup2_stdout(out);
    let _ = rustix::stdio::dup2_stderr(err);
}

fn silent() {
    if let Ok(n) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
        outputs(&n, &n);
    }
}

/// One render, as `kiln render` does it. `None`: nothing worth keeping is left.
fn work(c: UnixStream, out: &[OwnedFd], a: &Ask, kept: Option<Kept>, state: &Shared) -> Option<Kept> {
    let _ = c.set_read_timeout(None);
    std::env::set_current_dir(&a.cwd).ok()?;
    rustix::process::umask(rustix::fs::Mode::from_bits_retain(a.umask as _));
    let args = render::parse(&a.args, &a.cwd).ok()?;
    if (&c).write_all(b"begin\n").is_err() {
        // the caller went away while it waited for its turn
        return kept;
    }
    let config = kiln_mcp::Config::from_env();
    let mut srv = match kept {
        Some(k) => kiln_mcp::Server::with(config, k),
        None => kiln_mcp::Server::new(config),
    };
    srv.jobs.watch_card();
    lock(state).jobs = Some(srv.jobs.clone());
    outputs(&out[0], &out[1]);
    let (over, gone) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let watch = std::thread::spawn({
        let (c, over, gone, jobs) = (c.try_clone().ok()?, over.clone(), gone.clone(), srv.jobs.clone());
        move || {
            // the caller says nothing more: this ends with the job, or with the caller (Ctrl-C)
            let _ = (&c).read(&mut [0u8]);
            if !over.load(Ordering::SeqCst) {
                gone.store(true, Ordering::SeqCst);
                silent();
            }
            while !over.load(Ordering::SeqCst) {
                jobs.stop(&jobs.open());
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    });
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render::here(args, &mut srv)));
    over.store(true, Ordering::SeqCst);
    silent();
    if let Ok(code) = r {
        let _ = (&c).write_all(format!("exit {code}\n").as_bytes());
    }
    let _ = c.shutdown(std::net::Shutdown::Both);
    let _ = watch.join();
    // after a render that failed by itself the card may be in a bad state: the next one starts anew
    match r {
        Ok(code) if code != 1 || gone.load(Ordering::SeqCst) => srv.leave(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_is_taken_out_of_the_arguments() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let of = |v: &[&str], env| asked(&s(v), env).map(|(r, d)| (r.join(" "), d.map(|d| d.as_secs())));
        assert_eq!(of(&["a.kiln", "--res", "50%"], None), Ok(("a.kiln --res 50%".into(), None)));
        assert_eq!(of(&["a.kiln", "--keep", "--res", "50%"], None), Ok(("a.kiln --res 50%".into(), Some(300))));
        assert_eq!(of(&["--keep=90s", "a.kiln"], Some("1h")), Ok(("a.kiln".into(), Some(90))));
        assert_eq!(of(&["a.kiln"], Some("5m")), Ok(("a.kiln".into(), Some(300))));
        assert_eq!(of(&["a.kiln", "--keep"], Some("10m")), Ok(("a.kiln".into(), Some(600))));
        assert_eq!(of(&["a.kiln"], Some("0")), Ok(("a.kiln".into(), None)));
        assert_eq!(of(&["a.kiln", "--keeper"], None), Ok(("a.kiln --keeper".into(), None)));
        for bad in ["--keep=", "--keep=x", "--keep=-1m", "--keep=nan"] {
            assert!(of(&["a.kiln", bad], None).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_job_arrives_as_it_was_sent() {
        let a = Ask {
            args: vec!["a b.kiln".into(), "--res".into(), "50%".into()],
            scene: "/p/a b.kiln".into(),
            cwd: "/p".into(),
            idle: Duration::from_secs(90),
            umask: 0o22,
            who: "x\ny".into(),
        };
        let b = Ask::read(&a.json().to_string()).unwrap();
        assert_eq!((b.args, b.scene, b.cwd, b.idle, b.umask, b.who), (a.args, a.scene, a.cwd, a.idle, a.umask, a.who));
        assert!(Ask::read("{}").is_none());
    }
}
