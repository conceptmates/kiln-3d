//! `kiln render --hosts` with stub renderers and an `ssh` that stays on this machine.
#![cfg(all(unix, feature = "render", feature = "seq"))]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const KILN: &str = env!("CARGO_BIN_EXE_kiln");
const FILM: &str = "kiln 1
scene film
timeline fps=24 frames=1..20
render mode=fast res=64x36 far=auto
mat red base=0.8,0.1,0.1 base_tex=\"tex.png\"
mesh box cube size=1 mat=red
obj Box mesh=box
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
";

fn script(p: &Path, text: &str) {
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Net {
    d: PathBuf,
}

impl Net {
    fn new(name: &str) -> Net {
        let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&d);
        for s in ["bin", "home", "far/good", "far/weak", "far/none", "p"] {
            std::fs::create_dir_all(d.join(s)).unwrap();
        }
        // every host is a folder that takes the place of its home
        script(
            &d.join("bin/ssh"),
            &format!(
                "#!/bin/sh\nwhile [ \"$1\" = -o ]; do shift 2; done\nh=$1; shift\necho \"$h: $*\" >> {0}/said\nexport HOME={0}/far/$h; cd $HOME || exit 255\nexec sh -c \"$*\"\n",
                d.display()
            ),
        );
        // renders the first frame of what it is given, then breaks
        script(
            &d.join("weak"),
            &format!(
                "#!/bin/sh\n[ \"$2\" = --probe ] && exec {KILN} \"$@\"\nf=$2 o=$3 r=${{4%%..*}}; shift 4\n{KILN} farm-part \"$f\" \"$o\" \"$r\" \"$@\"\necho 'E_NO_GPU: it broke' >&2; exit 1\n"
            ),
        );
        std::fs::write(
            d.join("home/hosts"),
            format!("good kiln={KILN}\nweak kiln={}/weak speed=0.5\nnone kiln=/no/such/kiln\n", d.display()),
        )
        .unwrap();
        std::fs::write(d.join("p/film.kiln"), FILM).unwrap();
        std::fs::write(d.join("p/tex.png"), "x").unwrap();
        std::fs::write(d.join("p/private.txt"), "not part of the film").unwrap();
        Net { d }
    }

    fn render(&self, args: &[&str]) -> (bool, String, String) {
        let path = format!("{}:{}", self.d.join("bin").display(), std::env::var("PATH").unwrap());
        let o = Command::new(KILN)
            .current_dir(self.d.join("p"))
            .env("PATH", path)
            .env("KILN_HOME", self.d.join("home"))
            .env("KILN_MCP_BACKEND", "stub")
            .args(["render", "film.kiln"])
            .args(args)
            .output()
            .unwrap();
        let t = |b| String::from_utf8_lossy(b).into_owned();
        (o.status.success(), t(&o.stdout), t(&o.stderr))
    }

    fn frames(&self) -> PathBuf {
        std::fs::read_dir(self.d.join("p"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().contains("o.frames-"))
            .unwrap()
    }
}

#[test]
fn a_broken_host_gives_its_frames_back_and_a_second_start_does_the_rest() {
    let n = Net::new("farm");
    if Command::new("rsync").arg("--version").output().is_err() {
        kiln_skip::skip("rsync is not installed");
        return;
    }
    let (ok, out, err) = n.render(&["--hosts", "good,none,weak", "-o", "o.mp4", "--parts", "2"]);
    assert!(ok, "{out}{err}");
    let said = std::fs::read_to_string(n.d.join("said")).unwrap();
    let pieces: Vec<&str> = said.lines().filter(|l| l.contains("farm-part") && !l.contains("--probe")).collect();
    assert!(!pieces.is_empty() && pieces.iter().all(|l| l.contains("KILN_PARTS=2")), "{said}");
    assert!(out.starts_with("done fast 20 frames @24fps 64x36"), "{out}");
    assert!(out.contains("\n! far= is off with --hosts"), "{out}");
    assert!(err.contains("host none: out: kiln not found there"), "{err}");
    assert!(n.d.join("p/o.mp4").is_file());
    let f = n.frames();
    let count = || std::fs::read_dir(&f).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("f_")).count();
    assert_eq!(count(), 20);
    // only the scene's files went over, and nothing stays there
    assert!(f.join("scene/tex.png").is_file() && !f.join("scene/private.txt").exists());
    assert!(std::fs::read_dir(n.d.join("far/good/.cache/kiln-farm")).unwrap().next().is_none());

    for i in [3, 4, 11] {
        std::fs::remove_file(f.join(format!("f_{i:06}.png"))).unwrap();
    }
    let (ok, out, err) = n.render(&["--hosts", "local", "-o", "o.mp4"]);
    assert!(ok && err.contains("17 are there already") && out.contains("(local 3)"), "{out}{err}");

    // nobody left: the finished frames stay, and the answer says what to do
    std::fs::remove_file(f.join("f_000003.png")).unwrap();
    let (ok, _, err) = n.render(&["--hosts", "none", "-o", "o.mp4"]);
    assert!(!ok && err.contains("1 of 20 frames are missing (first: 3)"), "{err}");
    assert_eq!(count(), 19);
}

/// What a film is drawn with is found out once, by the fastest machine that can, and stands beside the scene.
#[test]
fn one_host_finds_out_what_a_film_needs() {
    use kiln_tune::notebook::{Block, Line, Notebook};
    let n = Net::new("farm_tune");
    if Command::new("rsync").arg("--version").output().is_err() {
        kiln_skip::skip("rsync is not installed");
        return;
    }
    let (d, p) = (n.d.display(), n.d.join("p"));
    let scene = FILM.replace("render mode=fast res=64x36 far=auto", "render mode=pt res=480x270 tune=auto");
    std::fs::write(p.join("film.kiln"), &scene).unwrap();
    // the tests themselves need a card: this one has the result ready
    let line = |name: &str, a, b, spp| Line { name: name.into(), frames: [a, b], set: kiln_tune::Set::plain().with("spp", spp), ..Line::default() };
    let lines = vec![line("A", 1, 8, 12.0), line("B", 9, 20, 16.0)];
    let found = Block { frames: [1, 20], size: [480, 270], fps: 24.0, key: 7, lines, machine: "m".into(), ..Block::default() };
    let book = |blocks| Notebook { film: "film.kiln".into(), blocks, unread: 0, old: false };
    std::fs::write(n.d.join("found"), book(vec![found.clone()]).text()).unwrap();
    let host = |name: &str, tests: &str| {
        std::fs::create_dir_all(n.d.join("far").join(name)).unwrap();
        let all = format!("#!/bin/sh\ncase $2 in\n--probe) {KILN} \"$@\" | sed 's/-$/oidn/';;\n--tune) {tests};;\n*) exec {KILN} \"$@\";;\nesac\n");
        script(&n.d.join(name), &all);
    };
    // as `kiln tune` ends there: the reason stands in its reply
    host("bad", "echo 'job 1 running 0/20f 10.0s tests' >&2; echo 'job 1 failed tests of pt 20f 480x270: E_GPU: not tuned: the card is gone'; exit 1");
    let said = "job 1 done 1.0s tests of pt 20f 480x270\\ntuned: 1.2 s a frame, plain about 5.0; 2 stretches, seen 0.9 of 1\\ntune film.kiln 480x270, by Kiln\\n! an old line";
    host("fast", &format!("echo \"$*\" >> {d}/tests; cp {d}/found \"${{3%.kiln}}.tune\"; printf '{said}\\n'"));
    host("slow", "exit 1");
    std::fs::write(n.d.join("home/hosts"), format!("slow kiln={d}/slow\nfast kiln={d}/fast speed=2\nbad kiln={d}/bad speed=3\n")).unwrap();

    let (ok, out, err) = n.render(&["--hosts", "slow,fast,bad", "-o", "o.mp4"]);
    assert!(ok && out.starts_with("done pt 20 frames @24fps 480x270"), "{out}{err}");
    assert!(err.contains("host bad: E_GPU: the card is gone") && err.contains(", pt 480x270 spp=12..16 by tune, "), "{err}");
    assert!(out.ends_with("\ntuned on fast: 1.2 s a frame, plain about 5.0; 2 stretches, seen 0.9 of 1\n"), "{out}");
    let tests = || std::fs::read_to_string(n.d.join("tests")).unwrap();
    assert!(tests().lines().count() == 1 && tests().contains("/film.kiln --frames 1..20 --res 480x270 --denoise oidn"), "{}", tests());
    // the notebook has the key of the scene here, the scene is as it was, and every machine had the lines
    let mine = Notebook::read(&p.join("film.tune")).unwrap();
    assert!(mine.blocks[0].key != 7 && mine == book(vec![Block { key: mine.blocks[0].key, ..found }]), "{mine:?}");
    assert_eq!(std::fs::read_to_string(p.join("film.kiln")).unwrap(), scene);
    let copy = std::fs::read_to_string(n.frames().join("scene/film.kiln")).unwrap();
    assert!(copy.ends_with("\ntune hosts0 frames=1..8 spp=12 poses=1\ntune hosts1 frames=9..20 spp=16 poses=1\n"), "{copy}");
    // nothing of it stays, here or there
    assert!(std::fs::read_dir(&p).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".tune-")));
    for h in ["slow", "fast", "bad"] {
        assert!(std::fs::read_dir(n.d.join("far").join(h).join(".cache/kiln-farm")).unwrap().next().is_none(), "{h}");
    }

    // the same film again: known, and all of its frames are there
    let (ok, out, err) = n.render(&["--hosts", "slow", "-o", "o.mp4"]);
    assert!(ok && err.contains("20 are there already") && out.ends_with("\ntuned earlier; inspect what=tune\n"), "{out}{err}");
    let (ok, out, err) = n.render(&["--hosts", "slow", "-o", "o.mp4", "--spp", "4"]);
    assert!(ok && err.contains(" spp=4, ") && out.contains("\nnot tuned: this call names spp=4; "), "{out}{err}");
    // no machine can test: the film is plain
    std::fs::remove_file(p.join("film.tune")).unwrap();
    let (ok, out, err) = n.render(&["--hosts", "bad,slow", "-o", "plain.mp4"]);
    assert!(ok && err.contains(" spp=64, ") && out.contains("\n! not tuned: slow: ") && out.ends_with("; the film is drawn plain\n"), "{out}{err}");
    assert!(tests().lines().count() == 1 && !p.join("film.tune").exists());
}

#[test]
fn wrong_words_are_errors() {
    let n = Net::new("farm_words");
    for (a, want) in [
        (&["--hosts", "good,good"][..], "names good twice"),
        (&["--hosts", "-oProxyCommand=x"], "bad host name"),
        (&["--hosts", "good", "-o", "x.png"], "writes an .mp4"),
        (&["--hosts", "good", "--mode", "blender"], "--mode pt or --mode fast"),
        (&["--hosts", "good", "--frames", "1,5"], "one range"),
        (&["--hosts", "good=0"], "a number above 0"),
        (&["--hosts", "good", "--cam", "Close"], "--cam Close: no such camera"),
        (&["--hosts", "good", "--layers-as", "png"], "--layers-as does not go with --hosts"),
        (&["--hosts"], "needs names"),
    ] {
        let (ok, out, err) = n.render(a);
        assert!(!ok && err.contains(want), "{a:?}: {out}{err}");
    }
}

/// A box that turns, 50 frames.
fn turning() -> String {
    let (still, box_) = (FILM.replace(" base_tex=\"tex.png\"", ""), "obj Box mesh=box");
    let turns = "light Sun sun strength=3 rot=40,0,30\nclip go\ntrack go Box.rot linear 1:0,0,0 50:0,0,180";
    still.replace("frames=1..20", "frames=1..50").replace(box_, &format!("{box_}\n{turns}"))
}

/// A piece of `film` (50 frames); with `guest`, a second one asks for one still as soon as the first picture is there.
/// Returns the pictures, and how many of them were there when the guest had its still.
fn piece(d: &Path, film: &str, how: [&str; 4], stub: bool, guest: bool) -> Result<(Vec<Vec<u8>>, usize), String> {
    let _ = std::fs::remove_dir_all(d);
    std::fs::create_dir_all(d).unwrap();
    std::fs::write(d.join("s.kiln"), film).unwrap();
    std::fs::write(d.join("still.kiln"), turning()).unwrap();
    let start = |scene: &str, out: &str, frames: &str, [mode, w, h, spp]: [&str; 4]| {
        let mut c = Command::new(KILN);
        if stub {
            c.env("KILN_MCP_BACKEND", "stub").env("KILN_MCP_STUB_MS", "40");
        }
        if stub || out == "out" {
            c.env("KILN_MCP_LOCKS", d.join("card.lock"));
        }
        c.current_dir(d).stdin(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        c.args(["farm-part", scene, out, frames, mode, w, h, spp, "off"]).spawn().unwrap()
    };
    let mine = |f: usize| d.join(format!("out/f_{f:06}.png"));
    let mut a = start("s.kiln", "out", "1..50", how);
    let mut there = 0;
    if guest {
        while !mine(1).exists() && a.try_wait().unwrap().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // real pictures are made faster than a busy machine starts a program: there the lock is asked for here
        let lock = std::fs::File::options().append(true).create(true).open(d.join("card.lock")).unwrap();
        if !stub {
            lock.lock().unwrap();
        }
        let mut b = start("still.kiln", "one", "1", ["fast", "64", "36", "4"]);
        while !d.join("one/f_000001.png").exists() && b.try_wait().unwrap().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        there = (1..=50).filter(|f| mine(*f).exists()).count();
        // its stdin stays open until it is done
        let hold = b.stdin.take();
        assert!(b.wait().unwrap().success() && d.join("one/f_000001.png").exists());
        drop(hold);
    }
    let hold = a.stdin.take();
    let o = a.wait_with_output().unwrap();
    drop(hold);
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    Ok(((1..=50).map(|f| std::fs::read(mine(f)).unwrap()).collect(), there))
}

/// Somebody who wants one still while a piece is drawn has it before the piece ends, and the piece does not show it.
#[test]
fn a_still_goes_between_the_pictures_of_a_piece() {
    let film = turning();
    let edit = "kiln 1\nseq res=64x36 fps=24\nstrip a scene=still.kiln frames=1..50\n";
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("farm_turns");
    let (all, there) = piece(&d, &film, ["fast", "64", "36", "4"], true, true).unwrap();
    assert!(all.len() == 50 && (24..50).contains(&there), "{there}");
    for (text, how) in [(&film[..], ["pt", "64", "36", "4"]), (&film[..], ["fast", "64", "36", "4"]), (edit, ["edit-pt", "64", "36", "4"])] {
        let alone = match piece(&d, text, how, false, false) {
            Ok(p) => p.0,
            Err(e) if std::env::var_os("KILN_REQUIRE_GPU").is_none() => return kiln_skip::skip(e),
            Err(e) => panic!("{how:?}: {e}"),
        };
        let (shared, there) = piece(&d, text, how, false, true).unwrap();
        assert!((24..50).contains(&there), "{how:?}: the still came after {there} pictures");
        let off: Vec<usize> = (0..50).filter(|i| alone[*i] != shared[*i]).map(|i| i + 1).collect();
        assert!(off.is_empty(), "{how:?}: other pictures {off:?}");
    }
}
