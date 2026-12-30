//! `kiln render <scene.kiln> --hosts a,b`: one film on several machines, over plain `ssh` and `rsync`.
//!
//! - Every host gets whole ranges of frames, never alternate ones, and they end where the film cuts when there is a cut
//!   in reach ([`Plan`]): two GPUs differ in the last digits of a colour.
//! - The scene is copied together with the files it names, nothing else. All hosts render that one copy, so an edit
//!   of the scene in the meantime does not end up in half of the film.
//! - Each finished frame is a PNG in `<out>.frames-<key>/`. The key is the scene, its files, the settings and the
//!   renderer. The same command again renders the frames that are not there yet.
//! - A host that fails twice in a row gives its frames back to the others.
//! - How few samples a pt film needs is found out once, before its first frame, on the fastest host. It stands as `tune` lines in
//!   the copy.
//!
//! A host is `local` (this machine), a name from `$KILN_HOME/hosts`, or anything `ssh` understands. See [`hosts_file`].
//! The other side of the wire is `kiln farm-part`, which renders a list of frames and ends when its stdin closes.
use kiln_mcp::carry as files;
use crate::farm_plan::{edit_cuts, Plan};
use kiln_mcp::tools::{frames, resolution, seq_res, FAST_FINAL_SPP};
use kiln_mcp::tune::{self, Call, Shared};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// First word of the answer to `farm-part --probe`; the number changes with the protocol.
const HELLO: &str = "kiln-farm-2";
/// Without a new frame for so long a host counts as hung.
const STALL: Duration = Duration::from_secs(45 * 60);
/// How often frames are fetched from a host while it renders.
const FETCH: Duration = Duration::from_secs(5);
const SSH: [&str; 8] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=4",
];

/// One machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub name: String,
    /// What `ssh` connects to; `None` = this machine.
    pub ssh: Option<String>,
    /// The `kiln` program there.
    pub kiln: String,
    /// Work folder there, relative to the home folder.
    pub dir: String,
    /// Its share of the frames at the start (a fast host still takes over from a slow one).
    pub speed: f64,
    /// `NAME=value`, for example `KILN_OIDN=...`.
    pub env: Vec<String>,
    /// A command in front of `kiln`, for a machine with a queue for its GPU.
    pub wrap: Vec<String>,
}

fn fnv(h: u64, b: &[u8]) -> u64 {
    b.iter()
        .fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}
pub(crate) fn hash(parts: &[&[u8]]) -> u64 {
    parts
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |h, p| fnv(fnv(h, p), &[0]))
}

/// Split a line into words; `"..."` keeps spaces.
fn words(l: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (vec![], String::new(), false, false);
    for c in l.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn plain(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/@:%+-[]".contains(c))
}

/// The lines of `$KILN_HOME/hosts`, one host each:
///
/// ```text
/// # name  keys (all optional)
/// mini    ssh=me@mini.local kiln=tools/kiln dir=farm speed=2 env="KILN_OIDN=/opt/oidn"
/// ```
///
/// `ssh=` defaults to the name, `kiln=` to `kiln`, `dir=` to `.cache/kiln-farm`; `wrap=` is a command in front.
pub fn hosts_file(text: &str) -> Result<Vec<Host>, String> {
    let mut out: Vec<Host> = vec![];
    for (i, l) in text.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let at = |m: String| format!("hosts:{}: {m}", i + 1);
        let w = words(l);
        let mut h = host(&w[0]).map_err(at)?;
        for kv in &w[1..] {
            let (k, v) = kv
                .split_once('=')
                .ok_or_else(|| at(format!("{kv}: use key=value (ssh, kiln, dir, speed, env, wrap)")))?;
            let path = || {
                let v = v.strip_prefix("~/").unwrap_or(v);
                plain(v)
                    .then(|| v.to_string())
                    .ok_or_else(|| at(format!("{k}={v}: letters, digits and ._/@:%+- only")))
            };
            match k {
                "ssh" => h.ssh = Some(path()?),
                "kiln" => h.kiln = path()?,
                "dir" => h.dir = path()?,
                "speed" => {
                    h.speed = above_0(v).ok_or_else(|| at(format!("speed={v}: a number above 0")))?
                }
                "env" if v.contains('=') => h.env.push(v.into()),
                "env" => return Err(at(format!("env={v}: use env=\"NAME=value\""))),
                "wrap" => h.wrap = v.split_whitespace().map(String::from).collect(),
                _ => return Err(at(format!("unknown key {k} (ssh, kiln, dir, speed, env, wrap)"))),
            }
        }
        if out.iter().any(|o| o.name == h.name) {
            return Err(at(format!("{} is listed twice", h.name)));
        }
        out.push(h);
    }
    Ok(out)
}

fn above_0(s: &str) -> Option<f64> {
    s.parse().ok().filter(|s: &f64| s.is_finite() && *s > 0.0)
}

fn host(name: &str) -> Result<Host, String> {
    if !plain(name) {
        return Err(format!("bad host name '{name}'"));
    }
    Ok(Host {
        name: name.into(),
        ssh: (name != "local").then(|| name.into()),
        kiln: "kiln".into(),
        dir: ".cache/kiln-farm".into(),
        speed: 1.0,
        env: vec![],
        wrap: vec![],
    })
}

/// Quote for `sh`.
fn q(s: &str) -> String {
    if plain(s) {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// How the frames are rendered: the same for every host.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    /// `fast`, `pt`; for a file with strips `edit` (each scene as it is on its own), `edit-fast`, `edit-pt`.
    mode: String,
    res: [u32; 2],
    /// 0 = as each scene of an edit says; `denoise` `-` too.
    spp: u32,
    denoise: String,
    /// Some picture goes through Open Image Denoise.
    oidn: bool,
    /// The call names the samples: those of `tune` lines do not count.
    named: bool,
    /// The camera the call names.
    cam: Option<String>,
}

/// A copy of the scene and its files.
struct Sent {
    /// Its folder here, and the scene in it.
    dir: PathBuf,
    scene: String,
    /// Folders on the hosts: of all films of this scene, and in it of this copy.
    project: String,
    folder: String,
}

/// Everything the host threads share.
struct Job {
    look: Look,
    /// `f_000012.png` files.
    frames: PathBuf,
    copy: Sent,
    /// Names the folder of the frames on the hosts.
    key: String,
    plan: Mutex<Plan>,
    said: Mutex<Vec<String>>,
}

fn name_of(f: i32) -> String {
    format!("f_{f:06}.png")
}

fn list(v: &[i32]) -> String {
    match v {
        [a, .., b] if (*b - *a) as usize + 1 == v.len() => format!("{a}..{b}"),
        _ => v.iter().map(i32::to_string).collect::<Vec<_>>().join(","),
    }
}

impl Host {
    /// `kiln <args>` on this host, in `sub` of its work folder.
    fn command(&self, sub: &str, args: &[String]) -> Command {
        let Some(target) = &self.ssh else {
            let me = if self.kiln == "kiln" {
                std::env::current_exe().unwrap_or_else(|_| "kiln".into())
            } else {
                PathBuf::from(&self.kiln)
            };
            let mut c = match self.wrap.split_first() {
                Some((w, r)) => {
                    let mut c = Command::new(w);
                    c.args(r).arg(me);
                    c
                }
                None => Command::new(me),
            };
            c.args(args)
                .envs(self.env.iter().filter_map(|e| e.split_once('=')));
            return c;
        };
        let mut l = String::new();
        // `kiln=` is relative to the home folder like `dir=`, unless it is found by the PATH
        let kiln = match self.kiln.as_str() {
            k if k.contains('/') && !k.starts_with('/') => format!("\"$HOME\"/{k}"),
            k => k.into(),
        };
        if !sub.is_empty() {
            l += &format!("cd {} && ", q(&format!("{}/{sub}", self.dir)));
        }
        l += "env";
        // `--parts` counts there too; before the host's own words, which win
        if let Ok(n) = std::env::var("KILN_PARTS") {
            l += &format!(" {}", q(&format!("KILN_PARTS={n}")));
        }
        for e in &self.env {
            l += &format!(" {}", q(e));
        }
        for w in &self.wrap {
            l += &format!(" {}", q(w));
        }
        l += &format!(" {kiln}");
        for a in args {
            l += &format!(" {}", q(a));
        }
        self.ssh_line(target, &l)
    }

    fn ssh_line(&self, target: &str, l: &str) -> Command {
        let mut c = Command::new("ssh");
        c.args(SSH).arg(target).arg(format!("sh -c {}", q(l)));
        c
    }

    fn rsync(&self) -> Command {
        let mut c = Command::new("rsync");
        c.arg("-rltz").arg("-e").arg(format!("ssh {}", SSH.join(" ")));
        c
    }

    /// Does it answer, and with the same renderer?
    fn probe(&self, look: &Look) -> Result<(), String> {
        let out = run(self.command("", &["farm-part".into(), "--probe".into()]))?;
        let mut w = out.split_whitespace().skip_while(|w| *w != HELLO).skip(1);
        let src = w.next().ok_or(
            "its kiln is too old for --hosts, or not a kiln (set kiln=<path> in $KILN_HOME/hosts)",
        )?;
        if src != env!("KILN_SOURCE") {
            return Err(format!(
                "its kiln is built from other sources ({src}, here {}), the frames would not match; build the same version there",
                env!("KILN_SOURCE")
            ));
        }
        if look.oidn && w.next() != Some("oidn") {
            return Err(
                "no Open Image Denoise there, its frames would look different; set env=\"KILN_OIDN=<folder>\" for it in $KILN_HOME/hosts, or render with --denoise kiln".into(),
            );
        }
        Ok(())
    }

    /// The scene of a copy, as a program on this host finds it.
    fn at(&self, c: &Sent) -> String {
        match self.ssh {
            None => c.dir.join(&c.scene).to_string_lossy().into_owned(),
            Some(_) => format!("{}/{}", c.folder, c.scene),
        }
    }

    /// Copy the scene there.
    fn send(&self, c: &Sent) -> Result<(), String> {
        let Some(t) = &self.ssh else { return Ok(()) };
        let to = format!("{}/{}/{}", self.dir, c.project, c.folder);
        run(self.ssh_line(t, &format!("mkdir -p {}", q(&to))))?;
        let mut r = self.rsync();
        r.arg("--delete").arg(format!("{}/", c.dir.display())).arg(format!("{t}:{to}/"));
        run(r).map(|_| ())
    }

    /// `kiln tune` there: what it says. What it found stands beside the scenes of the copy here then.
    fn tune(&self, c: &Sent, args: &[String]) -> Result<String, String> {
        let a: Vec<String> = ["farm-part".into(), "--tune".into(), self.at(c)].into_iter().chain(args.iter().cloned()).collect();
        let said = held(self.command(&c.project, &a))?;
        if let Some(t) = &self.ssh {
            let mut r = self.rsync();
            r.args(["--include=*/", "--include=*.tune", "--exclude=*"]);
            r.arg(format!("{t}:{}/{}/{}/", self.dir, c.project, c.folder)).arg(format!("{}/", c.dir.display()));
            run(r)?;
        }
        Ok(said)
    }

    /// Fetch the frames that are ready.
    fn fetch(&self, job: &Job) -> Result<(), String> {
        let Some(t) = &self.ssh else { return Ok(()) };
        let mut c = self.rsync();
        c.arg("--exclude=*.part")
            .arg(format!("{t}:{}/{}/out-{}/", self.dir, job.copy.project, job.key))
            .arg(format!("{}/", job.frames.display()));
        run(c).map(|_| ())
    }

    /// Remove this film's two folders there.
    fn tidy(&self, job: &Job) {
        if let Some(t) = &self.ssh {
            let b = format!("{}/{}", self.dir, job.copy.project);
            let l = format!(
                "rm -rf {} {}; rmdir {} 2>/dev/null; true",
                q(&format!("{b}/out-{}", job.key)),
                q(&format!("{b}/{}", job.copy.folder)),
                q(&b)
            );
            let _ = run(self.ssh_line(t, &l));
        }
    }

    /// Render `fr`; frames arrive while it works.
    fn chunk(&self, job: &Job, fr: &[i32]) -> Result<(), String> {
        let out = match self.ssh {
            None => job.frames.to_string_lossy().into_owned(),
            Some(_) => format!("out-{}", job.key),
        };
        let l = &job.look;
        let mut a: Vec<String> = [
            "farm-part", &self.at(&job.copy), &out, &list(fr), &l.mode, &l.res[0].to_string(), &l.res[1].to_string(),
            &l.spp.to_string(), &l.denoise,
        ]
        .map(String::from)
        .to_vec();
        a.extend(l.named.then(|| "named".into()));
        a.extend(l.cam.as_ref().map(|c| format!("cam={c}")));
        let mut c = self.command(&job.copy.project, &a);
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", c.get_program().to_string_lossy()))?;
        let err = tail_of(&mut child);
        let have = || fr.iter().filter(|f| job.frames.join(name_of(**f)).exists()).count();
        let (mut n, mut news, mut fetched) = (have(), Instant::now(), Instant::now());
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s),
                Ok(None) => {}
                Err(e) => break Err(e.to_string()),
            }
            std::thread::sleep(Duration::from_millis(100));
            if fetched.elapsed() > FETCH {
                let _ = self.fetch(job);
                fetched = Instant::now();
                let now = have();
                if now > n {
                    (n, news) = (now, Instant::now());
                } else if news.elapsed() > STALL {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!("no new frame for {} min", STALL.as_secs() / 60));
                }
            }
        };
        let got = self.fetch(job);
        let status = status?;
        if !status.success() {
            let e = err.join().unwrap_or_default();
            return Err(if e.is_empty() { format!("ended with {status}") } else { e });
        }
        got
    }
}

/// The last line a child writes to stderr that says something.
fn tail_of(c: &mut Child) -> std::thread::JoinHandle<String> {
    let e = c.stderr.take();
    std::thread::spawn(move || {
        let mut b = vec![];
        if let Some(mut e) = e {
            let _ = e.read_to_end(&mut b);
        }
        last_line(&b)
    })
}

fn last_line(b: &[u8]) -> String {
    let t = String::from_utf8_lossy(b);
    let l = |f: &dyn Fn(&str) -> bool| t.lines().rev().map(str::trim).find(|l| f(l)).map(String::from);
    let s = l(&|l| l.contains("E_")).or_else(|| l(&|l| !l.is_empty()));
    kiln_mcp::out::clip(&s.unwrap_or_default(), 300).to_string()
}

/// Run to the end; stdout, or why it failed.
fn run(mut c: Command) -> Result<String, String> {
    let p = c.get_program().to_string_lossy().into_owned();
    let o = c
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{p}: {e}"))?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).into_owned());
    }
    let e = last_line(&o.stderr);
    Err(match (o.status.code(), e) {
        (Some(127), _) if p == "ssh" => {
            "kiln not found there (set kiln=<path> in $KILN_HOME/hosts)".into()
        }
        (_, e) if e.is_empty() => format!("{p} ended with {}", o.status),
        (_, e) => format!("{p}: {e}"),
    })
}

/// Run as long as this program does (its stdin stays open), at most [`STALL`]; stdout, or why it failed.
fn held(mut c: Command) -> Result<String, String> {
    let p = c.get_program().to_string_lossy().into_owned();
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{p}: {e}"))?;
    let (err, out) = (tail_of(&mut child), child.stdout.take());
    let out = std::thread::spawn(move || {
        let mut b = vec![];
        if let Some(mut o) = out {
            let _ = o.read_to_end(&mut b);
        }
        String::from_utf8_lossy(&b).into_owned()
    });
    let t = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if t.elapsed() > STALL => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no end after {} min", STALL.as_secs() / 60));
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if status.success() {
        return Ok(out);
    }
    // a job that failed says why in the reply, stderr has only how far it was
    let said = last_line(out.as_bytes());
    let why = said.find("E_").map_or(err, |i| said[i..].replacen("not tuned: ", "", 1));
    Err(if why.is_empty() { format!("ended with {status}") } else { why })
}

/// Tests find out what the frames are drawn with, on the first host that can make them: two hosts would find two answers. What the
/// reply says of it.
fn tests(films: &mut [(PathBuf, Shared)], hosts: &[Host], look: &Look, set: &files::Set, copy: &Sent, args: &[String]) -> Vec<String> {
    let mut order: Vec<&Host> = hosts.iter().collect();
    order.sort_by(|a, b| b.speed.total_cmp(&a.speed));
    let mut why = String::new();
    for h in order {
        eprintln!("host {}: tests find out what the film needs", h.name);
        let said = match h.probe(look).and_then(|()| h.send(copy)).and_then(|()| h.tune(copy, args)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("host {}: {e}", h.name);
                why = format!("{}: {e}", h.name);
                continue;
            }
        };
        for (file, t) in films.iter_mut() {
            if let Some(p) = set.place(file) {
                t.take(&copy.dir.join(p).with_extension("tune"));
            }
        }
        let l = said.lines().skip_while(|l| !l.starts_with("job ")).skip(1).take_while(|l| !l.starts_with("tune "));
        let on = |l: &str| if l.contains("not tuned") { l.into() } else { l.replace("tuned:", &format!("tuned on {}:", h.name)) };
        return l.filter(|l| l.contains("tuned:") || l.contains("! ")).map(on).collect();
    }
    vec![format!("! not tuned: {why}; the film is drawn plain")]
}

/// One host until nothing is left, or it fails twice in a row.
fn work(h: usize, host: &Host, job: &Job) -> Result<usize, String> {
    let gone = |e: String| {
        job.plan.lock().unwrap().drop_host(h);
        eprintln!("host {}: out: {e}", host.name);
        job.said.lock().unwrap().push(format!("{}: {e}", host.name));
        Err(e)
    };
    if let Err(e) = host.probe(&job.look).and_then(|()| host.send(&job.copy)) {
        return gone(e);
    }
    let (mut total, mut fails) = (0, 0);
    loop {
        let fr = {
            let mut p = job.plan.lock().unwrap();
            if p.over() {
                return Ok(total);
            }
            p.take(h)
        };
        if fr.is_empty() {
            // another host may still give frames back
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        let t = Instant::now();
        let r = host.chunk(job, &fr);
        let missing: Vec<i32> = fr
            .iter()
            .copied()
            .filter(|f| !job.frames.join(name_of(*f)).exists())
            .collect();
        let got = fr.len() - missing.len();
        total += got;
        job.plan.lock().unwrap().done(h, &fr, &missing, t.elapsed().as_secs_f64());
        if got > 0 {
            eprintln!(
                "host {}: {got} frames of {} in {:.0} s",
                host.name,
                list(&fr),
                t.elapsed().as_secs_f64()
            );
        }
        if missing.is_empty() {
            fails = 0;
            continue;
        }
        fails = if got > 0 { 1 } else { fails + 1 };
        let e = r.err().unwrap_or_else(|| "it ended without all its frames".into());
        if fails >= 2 {
            return gone(e);
        }
        eprintln!("host {}: {e}; trying again", host.name);
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn kiln_home() -> PathBuf {
    std::env::var_os("KILN_HOME").map(PathBuf::from).unwrap_or_else(|| {
        std::env::home_dir().unwrap_or_default().join(".kiln")
    })
}

/// The hosts of `--hosts a,b`.
fn chosen(arg: &str) -> Result<Vec<Host>, String> {
    let f = kiln_home().join("hosts");
    let known = match std::fs::read_to_string(&f) {
        Ok(t) => hosts_file(&t).map_err(|e| format!("{}: {e}", f.display()))?,
        Err(_) => vec![],
    };
    let mut out: Vec<Host> = vec![];
    for n in arg.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let (n, speed) = n.split_once('=').map_or((n, None), |(n, s)| (n, Some(s)));
        let h = known.iter().find(|h| h.name == n).cloned();
        let mut h = h.map_or_else(|| host(n), Ok)?;
        if let Some(s) = speed {
            h.speed = above_0(s).ok_or_else(|| format!("--hosts {n}={s}: a number above 0 (2 = twice as fast)"))?;
        }
        if out.iter().any(|o| o.name == h.name) {
            return Err(format!("--hosts names {n} twice"));
        }
        out.push(h);
    }
    if out.is_empty() {
        return Err("--hosts needs names: --hosts local,mini".into());
    }
    Ok(out)
}

/// `kiln render ... --hosts a,b`.
pub fn run_film(raw: &[String]) -> ExitCode {
    match film(raw) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err((code, e)) => {
            eprintln!("kiln render: {e}");
            ExitCode::from(code)
        }
    }
}

type Res<T> = Result<T, (u8, String)>;
fn bad(e: impl ToString) -> (u8, String) {
    (2, e.to_string())
}
fn failed(e: impl ToString) -> (u8, String) {
    (1, e.to_string())
}

fn film(raw: &[String]) -> Res<String> {
    let t0 = Instant::now();
    let mut rest = raw.to_vec();
    let i = rest.iter().position(|a| a == "--hosts").ok_or_else(|| bad("--hosts?"))?;
    let hosts = chosen(rest.get(i + 1).map_or("", |s| s)).map_err(bad)?;
    rest.drain(i..(i + 2).min(rest.len()));
    let cwd = std::env::current_dir().map_err(bad)?;
    let a = crate::render::parse(&rest, &cwd).map_err(bad)?;
    let arg = |k: &str| a.tool.get(k).and_then(|v| v.as_str());
    if let Some(k) = ["engine", "stills", "layers", "layers_as"].iter().find(|k| a.tool.contains_key(**k)) {
        return Err(bad(format!("--{} does not go with --hosts (every frame is kept as a PNG)", k.replace('_', "-"))));
    }
    let path = std::path::absolute(&a.scene).map_err(bad)?;
    let text = std::fs::read_to_string(&path).map_err(|e| bad(format!("{}: {e}", a.scene)))?;
    let doc = kiln_lang::seq::parse_doc(&text).map_err(|es| {
        let l: Vec<String> = es.iter().take(20).map(|e| format!("{}:{e}", a.scene)).collect();
        bad(l.join("\n"))
    })?;
    let edit = !doc.seq.strips.is_empty();
    let spp = a.tool.get("spp").and_then(|v| v.as_u64()).map(|n| n as u32);
    let te = |e: kiln_mcp::out::ToolError| bad(kiln_mcp::out::errors(&[e]));
    let asked = arg("frames").map(frames).transpose().map_err(te)?;
    if asked.as_ref().is_some_and(|all| all.windows(2).any(|w| w[1] != w[0] + 1)) {
        return Err(bad("--hosts renders one range of frames: --frames 1..240"));
    }
    let cam = arg("cam").map(String::from);
    // what a pt film of each scene is drawn with, and one exposure for all hosts: they do not measure
    let mut films: Vec<(PathBuf, Shared)> = vec![];
    let mut exposure = None;
    let (look, all, fps, cuts) = if edit {
        if cam.is_some() {
            return Err(bad("--cam is for a scene; the strips of a video edit name their cameras: strip s1 scene=main cam=Close"));
        }
        let mode = match arg("mode") {
            None => None,
            Some("fast") => Some(kiln_ir::Mode::Fast),
            Some("pt") => Some(kiln_ir::Mode::Pt),
            Some(m) => return Err(bad(format!("--mode {m}: --hosts renders with --mode pt or --mode fast"))),
        };
        let denoise = match arg("denoise") {
            None => None,
            Some(d) => Some(kiln_ir::Denoise::parse(d).ok_or_else(|| bad("--denoise oidn|kiln|off"))?),
        };
        let full = kiln_seq::settings(&doc, &Default::default()).map_err(bad)?;
        let res = arg("res").map_or(Ok(full.1), |r| seq_res(full.1, r)).map_err(te)?;
        let ask = kiln_mcp::route::Ask {
            mode: mode.and_then(kiln_mcp::backend::NativeMode::of),
            spp,
            denoise,
            draft: false,
        };
        let base = path.parent().unwrap_or(Path::new("/"));
        let all: Vec<i32> = asked.unwrap_or_else(|| (full.2[0]..=full.2[1]).collect());
        let mut oidn = false;
        for s in kiln_seq::sources::shown(&doc.seq, doc.scene.as_ref(), base, all.iter().copied()).map_err(bad)? {
            let r = kiln_mcp::route::native(&s.scene, &ask, res);
            let pt = r.mode == kiln_mcp::backend::NativeMode::Pt;
            oidn |= pt && r.denoise == kiln_ir::Denoise::Oidn;
            if pt && !s.pictures.is_empty() {
                let (frames, open) = tune::taken(&s.pictures);
                let open = tune::played(&s.scene, open);
                let file = s.file.unwrap_or_else(|| path.clone());
                let cam = s.cam.unwrap_or_default();
                let call = Call { file: file.clone(), spp: spp.is_some(), cam, edit: true, open, louder: s.louder, ..Call::default() };
                films.push((file, Shared::new(&s.scene, &s.dir, &call, &frames, r)));
            }
        }
        let look = Look {
            mode: arg("mode").map_or("edit".into(), |m| format!("edit-{m}")),
            res,
            spp: spp.unwrap_or(0),
            denoise: denoise.map_or("-", |d| d.as_str()).into(),
            oidn,
            named: spp.is_some(),
            cam: None,
        };
        let cuts = edit_cuts(&doc.seq, doc.scene.as_ref(), base, &all);
        (look, all, full.0, cuts)
    } else {
        let s = doc.scene.as_ref().ok_or_else(|| bad(format!("{}: no scene", a.scene)))?;
        let mut srv = kiln_mcp::Server::new(kiln_mcp::Config::from_env());
        srv.open(&a.scene).map_err(|e| bad(kiln_mcp::out::errors(&e)))?;
        let mode = arg("mode").map_or_else(|| srv.film_mode(), String::from);
        if mode != "fast" && mode != "pt" {
            return Err(bad(format!("--hosts renders with Kiln's own renderer, this scene asks for {mode}; say --mode pt or --mode fast")));
        }
        let pt = mode == "pt";
        let denoise = match arg("denoise") {
            None => s.render.denoise,
            Some(d) => kiln_ir::Denoise::parse(d).ok_or_else(|| bad("--denoise oidn|kiln|off"))?,
        };
        let look = Look {
            mode,
            res: resolution(s, arg("res")).map_err(te)?,
            spp: spp.unwrap_or(if pt { s.render.spp.max(1) } else { FAST_FINAL_SPP }),
            denoise: denoise.as_str().into(),
            oidn: pt && denoise == kiln_ir::Denoise::Oidn,
            named: spp.is_some(),
            cam: cam.clone(),
        };
        let mut own = s.clone();
        if cam.as_ref().is_some_and(|c| !own.look_through(c)) {
            return Err(bad(format!("--cam {}: no such camera", cam.unwrap_or_default())));
        }
        let (ev, said) = srv.film_exposure(cam.as_deref());
        exposure = ev;
        if !said.is_empty() {
            eprintln!("{}", said.trim());
        }
        let all: Vec<i32> = asked.unwrap_or_else(|| (s.timeline.start..=s.timeline.end).collect());
        if pt {
            let req = kiln_mcp::backend::FrameReq::new(kiln_mcp::backend::NativeMode::Pt, look.res, look.spp, denoise);
            let call = Call { file: path.clone(), spp: spp.is_some(), cam: cam.unwrap_or_default(), exposure, ..Call::default() };
            films.push((path.clone(), Shared::new(&own, path.parent().unwrap_or(Path::new("/")), &call, &all, req)));
        }
        let cuts = own.cuts(&all);
        (look, all, s.timeline.fps, cuts)
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let out = match arg("out") {
        Some(o) if o.to_lowercase().ends_with(".mp4") => PathBuf::from(o),
        Some(o) => return Err(bad(format!("{o}: --hosts writes an .mp4 (the frames stay next to it as PNGs)"))),
        None => dir.join("renders").join(format!("{stem}.mp4")),
    };

    kiln_mcp::backend::may_write(&out, true).map_err(|e| bad(kiln_mcp::out::errors(&[e.into()])))?;

    // the copy every host renders, and the folder of this film
    let mut set = files::collect(&path, &text).map_err(bad)?;
    let look_txt = format!("{look:?} {}", env!("KILN_SOURCE"));
    let key = |set: &files::Set, look: &str| format!("{:08x}", set.hash(look) as u32);
    // a folder beside the film in which nobody else works
    let folder = |end: String| -> Res<(PathBuf, std::fs::File)> {
        let mut name = out.file_stem().unwrap_or_default().to_os_string();
        name.push(end);
        let dir = out.with_file_name(name);
        std::fs::create_dir_all(&dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        let lock = std::fs::File::create(dir.join(".lock")).map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => Ok((dir, lock)),
            Err(_) => Err(failed(format!("{} is being rendered by another kiln", out.display()))),
        }
    };
    let me = Command::new("hostname").output().map(|o| o.stdout).unwrap_or_default();
    let safe: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let project = format!("{safe}-{:08x}", hash(&[&me, path.as_os_str().as_encoded_bytes()]) as u32);
    // the tests and the film share a folder there: big files go over once. The lines in it are of these frames alone
    let mine = key(&set, &format!("{look_txt} {}", list(&all)));
    let there = format!("scene-{mine}");
    let mut told: Vec<String> = vec![];
    if films.iter().any(|f| f.1.open().is_some()) {
        let (dir, _lock) = folder(format!(".tune-{mine}"))?;
        let copy = dir.join("scene");
        let scene = set.write(&copy).map_err(failed)?;
        let sent = Sent { dir: copy, scene, project: project.clone(), folder: there.clone() };
        let mut args = vec!["--frames".into(), list(&all), "--res".into(), format!("{}x{}", look.res[0], look.res[1])];
        let more = [("--mode", arg("mode")), ("--denoise", Some(look.denoise.as_str()).filter(|d| *d != "-")), ("--cam", look.cam.as_deref())];
        more.into_iter().filter_map(|(k, v)| Some([k.to_string(), v?.to_string()])).for_each(|kv| args.extend(kv));
        told = tests(&mut films, &hosts, &look, &set, &sent, &args);
        let _ = std::fs::remove_dir_all(&dir);
    }
    let mut by: std::collections::BTreeMap<Option<PathBuf>, (&PathBuf, Vec<&Shared>)> = Default::default();
    for (file, t) in &films {
        let name = if edit { format!("{}: ", file.file_name().unwrap_or_default().to_string_lossy()) } else { String::new() };
        for l in t.said().iter().map(|l| format!("{name}{l}")) {
            if !told.contains(&l) {
                told.push(l);
            }
        }
        by.entry(set.place(file)).or_insert((file, vec![])).1.push(t);
    }
    for (file, all) in by.values() {
        set.append(file, &Shared::lines(all));
    }
    if let Some(ev) = exposure {
        set.append(&path, &format!("render exposure={ev}"));
    }
    let key = key(&set, &look_txt);
    let (fdir, _lock) = folder(format!(".frames-{key}"))?;
    let copy = fdir.join("scene");
    let scene = set.write(&copy).map_err(failed)?;
    let missing: Vec<i32> =
        all.iter().copied().filter(|f| !fdir.join(name_of(*f)).exists()).collect();
    let had = all.len() - missing.len();
    eprintln!(
        "{} frames {}, {} {}x{}{}, {} files; {}hosts {}",
        all.len(),
        list(&all),
        look.mode,
        look.res[0],
        look.res[1],
        match films.first().filter(|_| !edit) {
            Some((_, t)) => format!(" {}", t.label()),
            None if look.spp > 0 => format!(" {}spp", look.spp),
            None => String::new(),
        },
        set.count(),
        if had > 0 { format!("{had} are there already; ") } else { String::new() },
        hosts.iter().map(|h| h.name.as_str()).collect::<Vec<_>>().join(", ")
    );
    let speeds: Vec<f64> = hosts.iter().map(|h| h.speed).collect();
    let job = Arc::new(Job {
        look: look.clone(),
        frames: fdir.clone(),
        copy: Sent { dir: copy, scene, project, folder: there },
        key,
        plan: Mutex::new(Plan::new(&missing, &speeds, &cuts)),
        said: Mutex::default(),
    });
    let mut did = vec![];
    if !missing.is_empty() {
        let ts: Vec<_> = hosts
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, h)| {
                let job = job.clone();
                std::thread::spawn(move || (h.name.clone(), work(i, &h, &job)))
            })
            .collect();
        for t in ts {
            let (n, r) = t.join().map_err(|_| failed("a host thread panicked"))?;
            if let Ok(k) = r {
                did.push(format!("{n} {k}"));
            }
        }
    }
    let left: Vec<i32> =
        all.iter().copied().filter(|f| !fdir.join(name_of(*f)).exists()).collect();
    if !left.is_empty() {
        return Err(failed(format!(
            "{} of {} frames are missing (first: {}). {}\nthe finished ones are kept in {}; the same command goes on from there",
            left.len(),
            all.len(),
            left[0],
            job.said.lock().unwrap().join("; "),
            fdir.display()
        )));
    }
    encode(&doc, &dir, edit, &fdir, &all, fps, &look, &out).map_err(failed)?;
    for h in &hosts {
        h.tidy(&job);
    }
    let seams: Vec<String> = job.plan.lock().unwrap().seams().iter().map(i32::to_string).collect();
    if !seams.is_empty() {
        eprintln!("another machine goes on inside a shot at frame {}: look there for a jump in colour", seams.join(", "));
    }
    // the picture of the far world is planned for a whole shot, a host knows only its own frames
    let far = !edit && doc.scene.as_ref().is_some_and(|s| s.render.far.is_some());
    Ok(format!(
        "done {} {} frames @{fps}fps {}x{} in {:.0} s{} -> {}\nframes kept in {}{}{}",
        look.mode,
        all.len(),
        look.res[0],
        look.res[1],
        t0.elapsed().as_secs_f64(),
        if did.is_empty() { String::new() } else { format!(" ({})", did.join(", ")) },
        out.display(),
        fdir.display(),
        if far { "\n! far= is off with --hosts: its picture needs the whole shot, a machine gets only a part; every frame is drawn whole" } else { "" },
        told.iter().map(|l| format!("\n{l}")).collect::<String>()
    ))
}

fn read_png(p: &Path) -> Result<Vec<u8>, String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    kiln_mcp::preview::decode_png(&b).map(|i| i.rgba).map_err(|e| {
        // a broken frame would block every later start
        let _ = std::fs::remove_file(p);
        format!("{}: {e}; removed, the same command renders it again", p.display())
    })
}

/// The MP4 of finished frames; an edit gets its sound.
#[allow(clippy::too_many_arguments)]
fn encode(
    doc: &kiln_lang::seq::Doc,
    dir: &Path,
    edit: bool,
    fdir: &Path,
    all: &[i32],
    fps: f32,
    look: &Look,
    out: &Path,
) -> Result<(), String> {
    let part = out.with_file_name(format!(
        ".{}.part.mp4",
        out.file_stem().unwrap_or_default().to_string_lossy()
    ));
    if !edit {
        if std::env::var("KILN_MCP_BACKEND").as_deref() == Ok("stub") {
            for f in all {
                read_png(&fdir.join(name_of(*f)))?;
            }
            return std::fs::write(out, b"stub video\n").map_err(|e| e.to_string());
        }
        let fps = f64::from(fps);
        let o = doc.scene.as_ref().map_or_else(|| kiln_render::VideoOptions::film(fps, false), |s| kiln_render::VideoOptions::of(s, fps));
        let mut w = kiln_render::Mp4Writer::start(&part, look.res[0], look.res[1], &o)
            .map_err(|e| e.to_string())?;
        for f in all {
            w.push(read_png(&fdir.join(name_of(*f)))?).map_err(|e| e.to_string())?;
        }
        w.finish().map_err(|e| e.to_string())?;
    } else {
        // only the frames of this range, under names in their order
        let tmp = fdir.join("edit");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        for (i, f) in all.iter().enumerate() {
            files::link(&fdir.join(name_of(*f)), &tmp.join(format!("{i:07}.png")))?;
        }
        let n = all.len();
        let (se, range) = (|e: kiln_seq::Error| e.to_string(), [all[0], all[n - 1]]);
        let mut t = format!("kiln 1\nseq fps={fps} res={}x{}", look.res[0], look.res[1]);
        if doc.seq.loudness.is_some() || doc.seq.peak.is_some() {
            t += &format!(" peak={}", doc.seq.peak.unwrap_or(-1.0));
        }
        t += &format!("\nstrip film images=\"edit\" frames=1..{n} ch=1\n");
        if !doc.seq.sounds.is_empty() {
            let links = kiln_seq::motion::links(&doc.seq, doc.scene.as_ref(), dir, fps).map_err(se)?;
            let mix = kiln_seq::audio::mix_files(Path::new("ffmpeg"), dir, doc.scene.as_ref(), &doc.seq, range, fps, &links)
                .map_err(se)?;
            kiln_seq::audio::write_wav(&fdir.join("mix.wav"), &mix).map_err(se)?;
            t += &format!("sound mix file=mix.wav frames=1..{n}\n");
        }
        let d = kiln_lang::seq::parse_doc(&t).map_err(|e| e[0].to_string())?;
        kiln_seq::render(&d, fdir, &part, &Default::default(), &mut kiln_seq::NoScenes).map_err(se)?;
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_file(fdir.join("mix.wav"));
    }
    std::fs::rename(&part, out).map_err(|e| format!("{}: {e}", out.display()))
}

/// `kiln farm-part --probe`, `kiln farm-part --tune <arguments of kiln tune>`, or
/// `kiln farm-part <scene> <out dir> <frames> <fast|pt|edit[-fast|-pt]> <w> <h> <spp> <denoise> [named] [cam=Name]`: the side of a host.
pub fn run_part(a: &[String]) -> ExitCode {
    if a.first().is_some_and(|x| x == "--probe") {
        #[cfg(feature = "oidn")]
        let oidn = kiln_render::oidn_status().is_ok();
        #[cfg(not(feature = "oidn"))]
        let oidn = false;
        println!("{HELLO} {} {}", env!("KILN_SOURCE"), if oidn { "oidn" } else { "-" });
        return ExitCode::SUCCESS;
    }
    // the connection is gone when stdin closes: stop, somebody else has these frames now
    std::thread::spawn(|| {
        let mut b = [0u8; 256];
        while matches!(std::io::stdin().read(&mut b), Ok(n) if n > 0) {}
        std::process::exit(3);
    });
    if a.first().is_some_and(|x| x == "--tune") {
        return crate::render::tune(&a[1..]);
    }
    match part(a) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn save(out: &Path, f: i32, png: &[u8]) -> Result<(), String> {
    let (p, t) = (out.join(name_of(f)), out.join(format!("{}.part", name_of(f))));
    std::fs::write(&t, png)
        .and_then(|()| std::fs::rename(&t, &p))
        .map_err(|e| format!("{}: {e}", p.display()))
}

fn part(a: &[String]) -> Result<(), String> {
    let [scene, out, fr, mode, w, h, spp, denoise, more @ ..] = a else {
        return Err("kiln farm-part is the far side of kiln render --hosts".into());
    };
    let num = |s: &String| s.parse::<u32>().map_err(|_| format!("bad number {s}"));
    let (w, h, spp) = (num(w)?, num(h)?, num(spp)?);
    let fr = frames(fr).map_err(|e| kiln_mcp::out::errors(&[e]))?;
    let out = Path::new(out);
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let text = std::fs::read_to_string(scene).map_err(|e| format!("{scene}: {e}"))?;
    let doc = kiln_lang::seq::parse_doc(&text).map_err(|e| format!("{scene}:{}", e[0]))?;
    let dir = Path::new(scene).parent().unwrap_or(Path::new("."));
    let mut turn = Turn { locks: kiln_mcp::jobs::GpuLocks::from_env(), held: None, done: 0 };
    if let Some(m) = mode.strip_prefix("edit") {
        let o = kiln_seq::Options {
            mode: match m {
                "-fast" => Some(kiln_ir::Mode::Fast),
                "-pt" => Some(kiln_ir::Mode::Pt),
                _ => None,
            },
            spp: (spp > 0).then_some(spp),
            denoise: kiln_ir::Denoise::parse(denoise),
            res: Some([w, h]),
            ..Default::default()
        };
        while turn.done < fr.len() {
            let rest = &fr[turn.done..];
            turn.wait();
            // goes with the scenes in it before the next wait
            let mut scenes = kiln_mcp::gpu::EditScenes::default();
            let mut take = |s: kiln_seq::Still| {
                let px: Vec<u8> = s.rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
                let png = kiln_render::encode_png(s.w, s.h, &px).map_err(|e| e.to_string());
                png.and_then(|p| save(out, s.frame, &p)).map_err(|e| kiln_seq::Error::new("E_FILE", e, ""))?;
                Ok(turn.next())
            };
            kiln_seq::each_still(&doc, dir, rest, &o, &mut scenes, &mut take).map_err(|e| e.to_string())?;
            if turn.done >= fr.len() {
                kiln_mcp::jobs::end(scenes, 0);
            }
        }
        return Ok(());
    }
    let mut s = doc.scene.ok_or("no scene")?;
    let cam = more.iter().find_map(|x| x.strip_prefix("cam="));
    if cam.is_some_and(|c| !s.look_through(c)) {
        return Err(format!("no camera {}", cam.unwrap_or_default()));
    }
    let own = tune::lines(&s, more.iter().any(|x| x == "named"));
    let mode = if mode == "pt" {
        kiln_mcp::backend::NativeMode::Pt
    } else {
        kiln_mcp::backend::NativeMode::Fast
    };
    let req = kiln_mcp::backend::FrameReq::new(mode, [w, h], spp, kiln_ir::Denoise::parse(denoise).ok_or("bad denoise")?);
    let be = |e: kiln_mcp::backend::BackendError| format!("{}: {} ({})", e.code, e.msg, e.hint);
    while turn.done < fr.len() {
        let rest = &fr[turn.done..];
        turn.wait();
        let mut b = (kiln_mcp::Config::from_env().render)().map_err(be)?;
        b.sync(&s, dir).map_err(be)?;
        // these frames are a film of their own: `render still=auto` holds within them
        b.film_start(rest, &req).map_err(be)?;
        for &f in rest {
            let img = b.film_frame(f, &tune::req(&own, f, req)).map_err(be)?;
            save(out, f, &b.png(&img))?;
            match turn.next() {
                kiln_seq::Next::On => {}
                kiln_seq::Next::Afresh => b.afresh(),
                kiln_seq::Next::Stop => break,
            }
        }
        b.film_end(true);
        if turn.done >= fr.len() {
            kiln_mcp::jobs::end(b, 0);
        }
    }
    Ok(())
}

/// After so many pictures of a piece others may have the card.
const TURN: usize = 24;

/// The turns of a piece at the card: whoever wants one picture does not wait for the end of a film.
struct Turn {
    locks: kiln_mcp::jobs::GpuLocks,
    held: Option<kiln_mcp::jobs::Held>,
    /// Pictures made.
    done: usize,
}

impl Turn {
    fn wait(&mut self) {
        if self.held.is_none() {
            self.held = self.locks.acquire(None);
        }
    }

    /// After every picture. `Stop`: somebody else has the card now; let go of the scenes, then [`Turn::wait`]. The first
    /// picture of a turn starts afresh whether the card was away or not, so a piece is the same to the byte.
    fn next(&mut self) -> kiln_seq::Next {
        self.done += 1;
        if !self.done.is_multiple_of(TURN) {
            return kiln_seq::Next::On;
        }
        if !self.locks.0.is_empty() {
            self.held = None;
            std::thread::sleep(Duration::from_millis(100));
            self.held = self.locks.acquire(Some(Duration::ZERO));
            if self.held.is_none() {
                return kiln_seq::Next::Stop;
            }
        }
        kiln_seq::Next::Afresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_read() {
        let h = hosts_file("# mine\nmini ssh=me@mini.local kiln=~/tools/kiln dir=farm speed=2 env=\"A=b c\" wrap=\"q -x\"\n\nbox\n").unwrap();
        assert_eq!(h[0].ssh.as_deref(), Some("me@mini.local"));
        assert_eq!((h[0].kiln.as_str(), h[0].dir.as_str(), h[0].speed), ("tools/kiln", "farm", 2.0));
        assert_eq!((h[0].env[0].as_str(), h[0].wrap.len()), ("A=b c", 2));
        assert_eq!(h[1], host("box").unwrap());
        assert!(hosts_file("a ssh=-oProxyCommand=x").is_err());
        assert!(hosts_file("a dir=x;rm").unwrap_err().starts_with("hosts:1: "));
        assert!(hosts_file("a\na").is_err());
        assert_eq!(host("local").unwrap().ssh, None);
    }

    /// The other computer has a Unix shell; here one is needed to read the line as it does.
    #[cfg(unix)]
    #[test]
    fn remote_lines_are_quoted() {
        let mut h = host("box").unwrap();
        h.env = vec!["A=b c".into()];
        h.kiln = "tools/kiln".into();
        let c = h.command("p", &["farm-part".into(), "it's.kiln".into()]);
        let l = c.get_args().last().unwrap().to_string_lossy().into_owned();
        let o = Command::new("sh").arg("-c").arg(l.replace("cd ", "echo ")).output().unwrap();
        assert!(String::from_utf8_lossy(&o.stdout).starts_with(".cache/kiln-farm/p"), "{l}");
        assert!(l.contains("BatchMode") || c.get_args().any(|a| a == "BatchMode=yes"));
    }
}
