//! `kiln render --hosts` with stub renderers and an `ssh` that stays on this machine.
#![cfg(all(unix, feature = "render", feature = "seq"))]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const KILN: &str = env!("CARGO_BIN_EXE_kiln");
const FILM: &str = "kiln 1
scene film
timeline fps=24 frames=1..20
render mode=fast res=64x36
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
                "#!/bin/sh\nwhile [ \"$1\" = -o ]; do shift 2; done\nh=$1; shift\nexport HOME={}/far/$h; cd $HOME || exit 255\nexec sh -c \"$*\"\n",
                d.display()
            ),
        );
        // renders the first frame of what it is given, then breaks
        script(
            &d.join("weak"),
            &format!(
                "#!/bin/sh\n[ \"$2\" = --probe ] && exec {KILN} \"$@\"\n{KILN} farm-part \"$2\" \"$3\" ${{4%%..*}} \"$5\" \"$6\" \"$7\" \"$8\" \"$9\"\necho 'E_NO_GPU: it broke' >&2; exit 1\n"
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
    let (ok, out, err) = n.render(&["--hosts", "good,none,weak", "-o", "o.mp4"]);
    assert!(ok, "{out}{err}");
    assert!(out.starts_with("done fast 20 frames @24fps 64x36"), "{out}");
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
        (&["--hosts"], "needs names"),
    ] {
        let (ok, out, err) = n.render(a);
        assert!(!ok && err.contains(want), "{a:?}: {out}{err}");
    }
}
