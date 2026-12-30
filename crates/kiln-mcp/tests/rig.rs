//! Rig lines over MCP (stub backends): `key Arm.bone` becomes a bone key line, inspect joints / keys
//! read the rig, the checks flag an Euler flip with a fix that applies, rm drops rig lines.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Srv {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    id: u64,
}

impl Srv {
    fn start(dir: &Path) -> Srv {
        Srv::start_with(dir, true)
    }

    /// `stub`: stub render backends; else the build's own (native with feature `render`).
    fn start_with(dir: &Path, stub: bool) -> Srv {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"));
        if stub {
            cmd.env("KILN_MCP_BACKEND", "stub");
        }
        let mut child = cmd
            .current_dir(dir)
            .env("KILN_HOME", dir.join(".kiln-home"))
            .env_remove("KILN_ENV_DIRS")
            .env_remove("KILN_MCP_LOCKS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn kiln-mcp");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Srv {
            child,
            stdin,
            out,
            id: 0,
        };
        s.rpc(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
        );
        s.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        s
    }

    fn send(&mut self, line: &str) {
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(
            &json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
                .to_string(),
        );
        let mut s = String::new();
        self.out.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn call(&mut self, tool: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({"name": tool, "arguments": args}));
        let res = &r["result"];
        (
            res["content"][0]["text"].as_str().unwrap_or("").to_string(),
            res["isError"].as_bool().unwrap_or(false),
        )
    }

    fn ok(&mut self, tool: &str, args: Value) -> String {
        let (t, err) = self.call(tool, args.clone());
        assert!(!err, "{tool} {args}: {t}");
        t
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const SCENE: &str = "kiln 1
scene rig
timeline fps=30 frames=0..20
mesh box cube size=0.2
cam Cam pos=1,-8,2 rot=85,0,0
obj Rig pos=1,0,0
obj Hand mesh=box parent=Rig bone=lower
bone Rig.upper head=0,0,1 tail=0,0,2
bone Rig.lower head=0,0,2 tail=0,0,3 parent=upper connect
";

#[test]
fn rig_lines_over_mcp() {
    let d = dir("rig");
    std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));

    // the rig without Blender: bones posed by kiln-rig, the object on the bone at its tail
    let t = s.ok("inspect", json!({"what": "joints"}));
    assert!(
        t.starts_with("rig Rig (2 bones, carries Hand on lower): head / tail world m"),
        "{t}"
    );
    assert!(
        t.contains("\nRig.lower (parent upper) head 1,0,2 tail 1,0,3 len 1"),
        "{t}"
    );
    assert!(
        !t.contains("limbs") && !t.contains("feet"),
        "no body, no feet: {t}"
    );
    let t = s.ok("inspect", json!({"what": "bbox", "sel": "Hand"}));
    assert!(t.contains("Hand bb=0.9,-0.1,2.9..1.1,0.1,3.1"), "{t}");

    // `key Arm.bone` is a bone key line
    let t = s.ok(
        "edit",
        json!({"kiln": "key Rig.lower frame=0 rot=0,0,170\nkey Rig.lower frame=20 rot=0,0,-170"}),
    );
    assert!(t.starts_with("ok rev 1: obj Rig"), "{t}");
    let sc = s.ok("scene", json!({}));
    assert!(
        sc.contains("\npose Rig.lower frame=0 rot=0,0,170\npose Rig.lower frame=20 rot=0,0,-170"),
        "{sc}"
    );
    assert!(
        sc.contains("obj Hand mesh=box parent=Rig bone=lower"),
        "{sc}"
    );
    let t = s.ok("inspect", json!({"what": "keys"}));
    assert_eq!(
        t,
        "rig Rig: 1 of 2 bones keyed f0..20 (pose lines): lower rot ×2"
    );

    // the check: 170 -> -170 turns the long way; its fix applies and clears it
    let t = s.ok("inspect", json!({"what": "joints", "frames": "0,10"}));
    assert!(
        t.contains("\n! Rig.lower rot z flips 170° → -170° between keys f0 and f20: Blender turns it 340° the long way round\n"),
        "{t}"
    );
    // the fix markers became one checked block, as in edit replies
    assert!(
        t.ends_with("open: 1 ! item; this edit fixes 1:\npose Rig.lower frame=20 rot=0,0,190"),
        "{t}"
    );
    // halfway the long way round: back at rest
    assert!(t.contains("f10 head 1,0,2 tail 1,0,3"), "{t}");
    s.ok(
        "edit",
        json!({"kiln": "pose Rig.lower frame=20 rot=0,0,190"}),
    );
    let t = s.ok("inspect", json!({"what": "joints", "frames": "10"}));
    assert!(t.ends_with("rig Rig f0..20: no Euler flips"), "{t}");
    assert!(!t.contains("tail 1,0,3"), "{t}");

    // a key merges into the key at its frame; a bad bone names the close one
    s.ok(
        "edit",
        json!({"kiln": "key Rig.lower frame=20 pos=0,0.1,0 interp=step"}),
    );
    let sc = s.ok("scene", json!({}));
    assert!(
        sc.contains("\npose Rig.lower frame=20 loc=0,0.1,0 rot=0,0,190 interp=step"),
        "{sc}"
    );
    let (t, e) = s.call("edit", json!({"kiln": "key Rig.lowr frame=1 rot=0,0,1"}));
    assert!(
        e && t.contains("no bone 'Rig.lowr'; hint: did you mean 'Rig.lower'?"),
        "{t}"
    );
    let (t, e) = s.call("edit", json!({"kiln": "key Rig.lower frame=1 vis=off"}));
    assert!(e && t.contains("a bone key has no 'vis'"), "{t}");

    // rm: one key, a bone's keys; the armature takes its lines and the bone parenting along
    s.ok("edit", json!({"kiln": "rm pose Rig.lower frame=0"}));
    let sc = s.ok("scene", json!({}));
    assert!(!sc.contains("frame=0") && sc.contains("frame=20"), "{sc}");
    let (t, e) = s.call("edit", json!({"kiln": "rm ik Rig.lower"}));
    assert!(e && t.contains("no ik line for 'Rig.lower'"), "{t}");
    let t = s.ok("edit", json!({"kiln": "rm Rig"}));
    assert!(t.starts_with("ok rev 5: -obj Rig, obj Hand"), "{t}");
    let sc = s.ok("scene", json!({}));
    assert!(
        !sc.contains("Rig") && sc.trim_end().ends_with("\nobj Hand mesh=box"),
        "{sc}"
    );
}

/// The block after `this edit fixes N:` in a reply.
fn fix_block(t: &str) -> String {
    let i = t
        .find("this edit fixes ")
        .unwrap_or_else(|| panic!("no fix block: {t}"));
    t[i..].split_once(":\n").unwrap().1.to_string()
}

/// The rig checks on a character (`KILN_RIG_PARITY=<dir>` with `scene.kiln` + `scene.glb`, as
/// `tests/rig/mkvariant.py` makes from character_anim; skipped without it): its planted feet
/// slide; an arm keyed into the chest is flagged and its fix takes it out.
#[test]
fn rig_checks_on_character() {
    let Ok(src) = std::env::var("KILN_RIG_PARITY") else {
        kiln_skip::skip("KILN_RIG_PARITY not set");
        return;
    };
    let src = PathBuf::from(src);
    let d = dir("rig_character");
    std::fs::copy(src.join("scene.kiln"), d.join("scene.kiln")).unwrap();
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as link, symlink as link_dir};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link};
    link(src.join("scene.glb"), d.join("scene.glb")).unwrap();
    link_dir(src.join("tex"), d.join("tex")).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));
    // the walk slides: the toe rolls back along the ground, more than travel speed can take out
    let t = s.ok("inspect", json!({"what": "joints", "frames": "0"}));
    eprintln!("FEET {t}");
    assert!(
        t.contains("\n! Rig.foot.L slides 15 cm over f16..22 while planted"),
        "{t}"
    );
    assert!(t.contains("so key it still while it is down)"), "{t}");

    s.ok(
        "edit",
        json!({"kiln": "pose Rig.upper_arm.L frame=30 rot=0,0,-60"}),
    );
    let t = s.ok("inspect", json!({"what": "joints", "frames": "30"}));
    eprintln!("ARM {t}");
    assert!(t.contains("\n! Rig.upper_arm.L goes "), "{t}");
    let fx = fix_block(&t);
    assert!(fx.starts_with("pose Rig.upper_arm.L frame=30 rot="), "{fx}");
    s.ok("edit", json!({ "kiln": fx }));
    let t = s.ok("inspect", json!({"what": "joints", "frames": "30"}));
    eprintln!("ARM2 {t}");
    assert!(!t.contains("into the body"), "{t}");
}

/// `inspect what=bbox` of one object at `frame`: (min, max).
fn bbox(s: &mut Srv, obj: &str, frame: i32) -> ([f32; 3], [f32; 3]) {
    let t = s.ok(
        "inspect",
        json!({"what": "bbox", "sel": obj, "frame": frame}),
    );
    let bb = t
        .lines()
        .find(|l| l.starts_with(&format!("{obj} ")))
        .and_then(|l| l.split(" bb=").nth(1))
        .unwrap_or_else(|| panic!("no bbox for {obj}: {t}"));
    let bb = bb.split_whitespace().next().unwrap();
    let (a, b) = bb.split_once("..").unwrap();
    let v = |x: &str| -> [f32; 3] {
        let n: Vec<f32> = x.split(',').map(|c| c.parse().unwrap()).collect();
        [n[0], n[1], n[2]]
    };
    (v(a), v(b))
}

fn centre(b: ([f32; 3], [f32; 3])) -> [f32; 3] {
    [0, 1, 2].map(|i| 0.5 * (b.0[i] + b.1[i]))
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// The agent flow over MCP from an empty scene: `add part=biped_rig` (landmark empties), move
/// landmarks, `fit` (landmarks to bones), `bind` (automatic weights, kiln-rig bone heat), key a
/// bone; the deformed mesh is what the renderers get. `KILN_RIG_GPU=1` with a
/// `--no-default-features --features render` build (no Blender in it) runs the native server and
/// renders fast: the default route is native and the raised arm shows in the image.
#[test]
fn agent_rig_flow() {
    let gpu = std::env::var("KILN_RIG_GPU").is_ok();
    let d = dir("rig_flow");
    let mut s = Srv::start_with(&d, !gpu);
    s.ok("scene", json!({"open": "hero.kiln"}));

    // 1. a metarig and a body of parts (torso + legs, left arm along the A-pose arm)
    let t = s.ok(
        "edit",
        json!({"kiln": "cam Cam pos=0,-5,0.9 rot=90,0,0\nadd part=biped_rig name=Rig\nadd part=capsule r=0.16 h=1.62 name=Body at=0,0,0.04\nadd part=capsule r=0.05 h=0.6 name=ArmL at=0.48,0,0.9 rot=0,-29.4,0"}),
    );
    assert!(t.contains("\nArmL bb="), "{t}");
    let p = s.ok("inspect", json!({"what": "parts", "sel": "biped_rig"}));
    assert!(p.contains("`fit Rig`") && p.contains("knee_L"), "{p}");
    let rest = bbox(&mut s, "ArmL", 0);

    // 2. landmarks onto the mesh: knees a little forward
    s.ok(
        "edit",
        json!({"kiln": "obj Rig.knee_L pos=0.11,-0.03,0.46\nobj Rig.knee_R pos=-0.11,-0.03,0.46"}),
    );

    // 3. landmarks to bones, automatic weights
    let t = s.ok("edit", json!({"kiln": "fit Rig\nbind Body ArmL rig=Rig"}));
    assert!(t.contains("fit Rig: 14 bones from 19 landmarks"), "{t}");
    assert!(
        t.contains("\nbind Body rig=Rig: ") && t.contains("\nbind ArmL rig=Rig: "),
        "{t}"
    );
    let j = s.ok("inspect", json!({"what": "joints"}));
    assert!(j.starts_with("rig Rig (14 bones, deforms "), "{j}");
    assert!(
        j.contains("\nRig.shin_L (parent thigh_L) head 0.11,-0.03,0.46 "),
        "{j}"
    );
    let glbs = std::fs::read_dir(d.join("assets/rigs")).unwrap().count();
    assert_eq!(glbs, 2);
    // binding leaves the mesh where it was
    let b = bbox(&mut s, "ArmL", 0);
    assert!(
        dist(b.0, rest.0) < 2e-3 && dist(b.1, rest.1) < 2e-3,
        "{b:?} vs {rest:?}"
    );

    // 4. key the arm: it swings forward and up at frame 30, the body stays
    let t = s.ok(
        "edit",
        json!({"kiln": "key Rig.upper_arm_L frame=0 rot=0,0,0\nkey Rig.upper_arm_L frame=30 rot=0,0,-50"}),
    );
    assert!(t.starts_with("ok rev"), "{t}");
    let k = s.ok("inspect", json!({"what": "keys"}));
    assert!(k.contains("rig Rig: 1 of 14 bones keyed f0..30"), "{k}");
    let up = bbox(&mut s, "ArmL", 30);
    assert!(dist(centre(up), centre(rest)) > 0.15, "{up:?} vs {rest:?}");
    let body = (bbox(&mut s, "Body", 0), bbox(&mut s, "Body", 30));
    assert!(dist(centre(body.0), centre(body.1)) < 0.02, "{body:?}");

    // 5. native fast render, no Blender
    if gpu {
        let t = s.ok("render", json!({"frames": "0,30", "res": "320x240"}));
        assert!(t.contains("route: native fast"), "{t}");
        let mut pngs: Vec<PathBuf> = std::fs::read_dir(d.join("renders"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "png"))
            .collect();
        pngs.sort();
        assert_eq!(pngs.len(), 2, "{t}");
        let a = image::open(&pngs[0]).unwrap().to_luma8();
        let b = image::open(&pngs[1]).unwrap().to_luma8();
        let changed = a
            .pixels()
            .zip(b.pixels())
            .filter(|(x, y)| x.0[0].abs_diff(y.0[0]) > 24)
            .count();
        // the arm moved (some hundreds of pixels at 320x240), nothing else did
        assert!(
            (150..8000).contains(&changed),
            "{changed} pixels changed: {t}"
        );
    }
}

/// A `move` line of a bone goes with the bone, or the file would not open again.
#[test]
fn a_bone_takes_its_move_line_along() {
    let d = dir("rigmove");
    std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));
    s.ok("edit", json!({"kiln": "bone Rig.tail head=0,0,2 tail=0,0,1.5 parent=upper\nmove Rig.tail spring\nmove Rig.lower spring"}));
    s.ok("edit", json!({"kiln": "rm bone Rig.tail"}));
    let t = s.ok("scene", json!({}));
    assert!(!t.contains("Rig.tail") && t.contains("\nmove Rig.lower spring"), "{t}");
    s.ok("edit", json!({"kiln": "rm obj Rig"}));
    let t = s.ok("scene", json!({}));
    assert!(!t.contains("move Rig"), "{t}");
}
