//! `kiln render --keep`: the program that stays gives the same pictures, replies and exit codes as a render without it.
#![cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const FILE: &str = "kiln 1
scene demo
render mode=pt spp=4 res=96x64
timeline fps=24 frames=1..24
mat Red base=0.8,0.1,0.1
mesh box cube size=1
obj Box mesh=box mat=Red pos=0,0,0.5
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
light Sun sun strength=3 rot=-50,0,30
";

/// A folder with a scene and a home of its own; the program that stays goes with it.
struct Home {
    dir: PathBuf,
    stub: Option<&'static str>,
}

impl Home {
    /// `stub`: ms a picture takes the test renderer; `None`: the real one.
    fn new(name: &str, stub: Option<&'static str>) -> Home {
        // a socket needs a short path
        let dir = std::env::temp_dir().join(format!("kk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(dir.join("a.kiln"), FILE).unwrap();
        Home { dir, stub }
    }

    fn cmd(&self, args: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kiln"));
        c.args(args.split(' ')).current_dir(&self.dir).env("KILN_HOME", self.dir.join("home")).env_remove("KILN_KEEP");
        if let Some(ms) = self.stub {
            c.env("KILN_MCP_BACKEND", "stub").env("KILN_MCP_STUB_MS", ms);
        }
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    /// Exit code, reply and notes; the times in them are taken out.
    fn run(&self, args: &str) -> (i32, String, String) {
        let r = said(self.cmd(args).output().unwrap());
        println!("{args}: {r:?}");
        r
    }

    fn keep(&self) -> String {
        self.run("keep").1
    }

    /// Process id of the program that stays: it is the one whose line says `keep run` with this home.
    fn pid(&self) -> Option<u32> {
        let o = Command::new("lsof").args(["-t", self.dir.join("home/keep.lock").to_str().unwrap()]).output().ok()?;
        String::from_utf8_lossy(&o.stdout).lines().next()?.trim().parse().ok()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.cmd("keep stop").output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn said(o: Output) -> (i32, String, String) {
    let t = |b: &[u8]| {
        let t = String::from_utf8_lossy(b);
        // `1.2s`, `0.85s/f`, `53ms`: how long it took
        let time = |w: &str| {
            let n = w.trim_end_matches([';', ',']).trim_end_matches("/f").strip_suffix('s').map(|n| n.trim_end_matches('m'));
            n.is_some_and(|n| n.parse::<f64>().is_ok())
        };
        t.lines().map(|l| l.split(' ').map(|w| if time(w) { "TIME" } else { w }).collect::<Vec<_>>().join(" ") + "\n").collect()
    };
    (o.status.code().unwrap_or(-1), t(&o.stdout), t(&o.stderr))
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn write(p: &Path, from: &str, to: &str) {
    let t = std::fs::read_to_string(p).unwrap();
    assert!(t.contains(from), "{from}");
    std::fs::write(p, t.replace(from, to)).unwrap();
}

/// Everything a caller sees, both ways, one after the other.
#[test]
fn a_kept_scene_answers_as_a_new_program_does() {
    let (a, b) = (Home::new("same1", Some("1")), Home::new("same2", Some("1")));
    let both = |args: &str| {
        let (x, y) = (a.run(args), b.run(&format!("{args} --keep")));
        assert_eq!(x, y, "{args}");
        x
    };
    assert_eq!(both("render a.kiln --frames 1 -o x.png").0, 0);
    assert!(b.keep().contains("a.kiln: ") && a.keep() == "keeping nothing\n");
    // job numbers, notes and warnings do not go on from the last render
    assert!(both("render a.kiln --frames 1 -o x.png").1.contains("job 1 done"));
    assert_eq!(both("render a.kiln --frames 1..3 -o x.mp4").0, 0);
    let (x, y) = (std::fs::read(a.dir.join("x.png")).unwrap(), std::fs::read(b.dir.join("x.png")).unwrap());
    assert_eq!(x, y);
    // mistakes: in the call, in the file, in what is asked for
    assert_eq!(both("render a.kiln --bogus").0, 2);
    both("render none.kiln");
    assert_eq!(both("render none.kiln --cam Nobody --res x").0, 2);
    assert_eq!(both("render a.kiln --cam Nobody").0, 1);
    for h in [&a, &b] {
        write(&h.dir.join("a.kiln"), "mesh=box", "mesh=bux");
    }
    assert_eq!(both("render a.kiln --frames 1").0, 2);
    // somebody else mends the file: the next render has it
    for h in [&a, &b] {
        write(&h.dir.join("a.kiln"), "mesh=bux", "mesh=box");
    }
    assert_eq!(both("render a.kiln --frames 1").0, 0);
}

#[test]
fn it_goes_when_it_should() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new("goes", Some("1"));
    let render = |more: &str| assert_eq!(h.run(&format!("render a.kiln --frames 1 {more}")).0, 0);
    render("--keep");
    let one = h.pid().unwrap();
    let sock = h.dir.join("home/keep.sock");
    assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
    render("--keep");
    assert_eq!(h.pid(), Some(one));
    // another scene in its place, in the same program
    std::fs::copy(h.dir.join("a.kiln"), h.dir.join("b.kiln")).unwrap();
    assert_eq!(h.run("render b.kiln --frames 1 --keep").0, 0);
    assert!(h.keep().contains("b.kiln: "));
    // other settings: another program
    let o = h.cmd("render b.kiln --frames 1 --keep").env("KILN_LOOKS", "0").output().unwrap();
    assert_eq!(said(o).0, 0);
    assert!(h.pid().is_some_and(|p| p != one));
    assert_eq!(h.run("keep stop").1, "let go\n");
    assert!(!sock.exists() && h.pid().is_none());
    assert_eq!((h.run("keep stop").1, h.keep()), ("keeping nothing\n".into(), "keeping nothing\n".into()));
    // idle for long enough
    let o = h.cmd("render a.kiln --frames 1").env("KILN_KEEP", "6s").output().unwrap();
    assert_eq!(said(o).0, 0);
    assert!(h.pid().is_some());
    until("it stays for ever", || h.pid().is_none());
    assert!(!sock.exists());
}

fn start(h: &Home, args: &str) -> Child {
    h.cmd(args).spawn().unwrap()
}

#[test]
fn a_render_ends_without_the_other() {
    let h = Home::new("ends", Some("100"));
    assert_eq!(h.run("render a.kiln --frames 1 --keep").0, 0);
    let pid = h.pid().unwrap();
    // Ctrl-C: the render is over at the next picture, the program stays
    let mut c = start(&h, "render a.kiln --frames 1..100 -o long.mp4 --keep");
    until("no render", || h.keep().contains("rendering"));
    std::thread::sleep(Duration::from_millis(300));
    c.kill().unwrap();
    c.wait().unwrap();
    let t = Instant::now();
    until("the render goes on", || h.keep().contains("idle"));
    assert!(t.elapsed() < Duration::from_secs(4) && !h.dir.join("long.mp4").exists());
    assert_eq!(h.pid(), Some(pid));
    // two at once: one after the other, both done
    let all: Vec<Child> = (0..3).map(|i| start(&h, &format!("render a.kiln --frames 1..4 -o m{i}.mp4 --keep"))).collect();
    for (i, c) in all.into_iter().enumerate() {
        assert_eq!(said(c.wait_with_output().unwrap()).0, 0);
        assert!(h.dir.join(format!("m{i}.mp4")).exists());
    }
    assert_eq!(h.pid(), Some(pid));
    // the program is killed in the middle: the command renders by itself
    let c = start(&h, "render a.kiln --frames 1..10 -o k.mp4 --keep");
    until("no render", || h.keep().contains("rendering"));
    std::thread::sleep(Duration::from_millis(200));
    assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    let (code, out, err) = said(c.wait_with_output().unwrap());
    assert!(code == 0 && out.contains("job 1 done") && err.contains("rendering without it"), "{out}{err}");
    assert!(h.dir.join("k.mp4").exists());
    // what it left lying around is no hindrance
    assert_eq!(h.run("render a.kiln --frames 1 --keep").0, 0);
    assert!(h.pid().is_some_and(|p| p != pid));
}

/// Ctrl-C while the render still waits for the card: the scene stays loaded, and its renderer takes the next one.
#[test]
fn a_render_that_never_began_leaves_the_scene() {
    let h = Home::new("queue", Some("1"));
    let lock = h.dir.join("card.lock");
    let cmd = |args: &str| {
        let mut c = h.cmd(args);
        c.env("KILN_MCP_LOCKS", &lock);
        c
    };
    let one = |out: &str| said(cmd(&format!("render a.kiln --frames 1 -o {out} --keep")).output().unwrap()).0;
    assert_eq!(one("a.png"), 0);
    let pid = h.pid().unwrap();
    let card = std::fs::File::open(&lock).unwrap();
    card.lock().unwrap();
    let mut c = cmd("render a.kiln --frames 1..100 -o long.mp4 --keep").spawn().unwrap();
    until("no render", || h.keep().contains("rendering"));
    std::thread::sleep(Duration::from_millis(300));
    c.kill().unwrap();
    c.wait().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    card.unlock().unwrap();
    until("the scene is gone", || h.keep().contains("idle"));
    assert_eq!((h.pid(), one("b.png")), (Some(pid), 0));
    assert_eq!(h.pid(), Some(pid));
    assert!(h.dir.join("b.png").exists() && !h.dir.join("long.mp4").exists());
}

/// The real renderer: the same picture to the last byte, also after somebody else changed the file; a render without
/// `--keep` has the card for itself.
#[test]
fn the_picture_is_the_same() {
    let (a, b) = (Home::new("pic1", None), Home::new("pic2", None));
    let first = a.run("render a.kiln --frames 1 -o x.png");
    if first.0 != 0 && std::env::var_os("KILN_REQUIRE_GPU").is_none() {
        return kiln_skip::skip("no GPU");
    }
    let edits = [("Box mesh=box", "Box mesh=box"), ("pos=0,0,0.5", "pos=0.7,0,0.5"), ("rot=-50,0,30", "rot=-20,0,80"), ("size=1", "size=1.5")];
    for (i, (from, to)) in edits.iter().enumerate() {
        for h in [&a, &b] {
            write(&h.dir.join("a.kiln"), from, to);
        }
        let (x, y) = (a.run("render a.kiln --frames 1 -o x.png"), b.run("render a.kiln --frames 1 -o x.png --keep"));
        // the first picture of a build says how long it was prepared
        assert_eq!((x.0, &x.1), (0, &y.1), "{to}: {}", y.2);
        let of = |h: &Home| std::fs::read(h.dir.join("x.png")).unwrap();
        assert!(of(&a) == of(&b), "{to}: another picture ({i})");
        // the card is asked every two seconds
        until("nothing about the card", || b.keep().contains("MB on the card"));
    }
    assert_eq!(b.run("render a.kiln --frames 1").0, 0);
    assert_eq!(b.keep(), "keeping nothing\n");
}
