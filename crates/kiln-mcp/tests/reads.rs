//! `inspect` reads that replace bpy `run` calls (agent test v8: 11 of 13 were reads): keys,
//! rot, joints, mesh/planes, lineart and tex, over MCP with stub backends (no GPU, no Blender).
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
        let mut child = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"))
            .current_dir(dir)
            .env("KILN_HOME", dir.join(".kiln-home"))
            .env("KILN_MCP_BACKEND", "stub")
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
scene reads
timeline fps=30 frames=0..30
mat ink base=0,0,0 unlit=true
mat card base=1,1,1 alpha=blend base_tex=star
tex star star points=5 inner=0.4 fill=#ff4fa0
mesh box cube size=1
mesh tri poly r=0.3 sides=3 mat=card
cam Cam pos=0,-8,1 rot=85,0,0
obj Wall mesh=box pos=0,3,1.5 scale=4,0.1,1.5 outline=0.05 ink=ink
obj Tri mesh=tri pos=0,0,1 rot=90,0,0
obj Rig pos=1,0,0
obj a parent=Rig
obj b parent=a pos=0,0,1
obj c parent=b pos=0,0,1
skin Rig joints=a,b,c
clip anim
track anim a.rot linear 0:0,0,0 30:0,90,0
track anim Tri.rot linear 0:90,0,0 30:90,0,360
lineart Lines source=scene edges=contour,crease
";

#[test]
fn reads_answer_the_v8_bpy_questions() {
    let d = dir("reads");
    std::fs::write(d.join("scene.kiln"), SCENE).unwrap();
    let mut s = Srv::start(&d);
    s.ok("scene", json!({"open": "scene.kiln"}));

    // keys: the clip, which objects it moves, each track's keys and how a rotation turns
    let t = s.ok("inspect", json!({"what": "keys"}));
    assert!(
        t.contains("clip anim (inline): 2 objects (Tri,a) f0..30, 2 tracks"),
        "{t}"
    );
    assert!(
        t.contains("a [anim] rot° 2 keys f0..30 linear: f0 0,0,0 f30 0,90,0; spins 90° about +y"),
        "{t}"
    );
    assert!(
        t.contains("Tri [anim] rot° 2 keys") && t.contains("spins 360° about +z"),
        "{t}"
    );

    // rot: mode, parent, local Euler and quaternion, world, and a joint's pose from rest
    let t = s.ok(
        "inspect",
        json!({"what": "rot", "sel": "a", "frames": "0,30"}),
    );
    assert!(
        t.contains("a euler XYZ (keyed) parent=Rig: f0 rot 0,0,0 q 1,0,0,0 world 0,0,0 pose 0,0,0 | f30 rot 0,90,0 q 0.707,0,0.707,0 world 0,90,0 pose 0,90,0"),
        "{t}"
    );
    // no sel: the objects with rotation keys, five frames across the timeline
    let t = s.ok("inspect", json!({"what": "rotation"}));
    assert!(
        t.contains("\na euler XYZ (keyed)") && t.contains("\nTri euler XYZ (keyed)"),
        "{t}"
    );
    assert!(
        t.contains("f0 ") && t.contains("f7 ") && t.contains("f30 "),
        "{t}"
    );

    // joints: world head and tail (child joint head) per frame
    let t = s.ok("inspect", json!({"what": "joints", "frames": "0,30"}));
    assert!(t.contains("skin Rig (3 joints, rig Rig)"), "{t}");
    assert!(
        t.contains("a f0 head 1,0,0 tail 1,0,1 len 1 | f30 head 1,0,0 tail 2,0,0 len 1"),
        "{t}"
    );
    assert!(
        t.contains("b (parent a) f0 head 1,0,1 tail 1,0,2 len 1"),
        "{t}"
    );
    let t = s.ok("inspect", json!({"what": "bones", "sel": "c"}));
    assert!(
        t.contains("\nc (parent b) head 1,0,2") && !t.contains("\na "),
        "{t}"
    );

    // mesh / planes: counts, dims, the wall's distinct world planes; where a triangle points
    let t = s.ok("inspect", json!({"what": "planes", "sel": "Wall"}));
    assert!(
        t.contains("dims=4,0.1,1.5") && t.contains("planes x=-2,2 y=2.95,3.05 z=0.75,2.25"),
        "{t}"
    );
    assert!(t.contains("points=8"), "{t}");
    let t = s.ok("inspect", json!({"what": "mesh", "sel": "Tri"}));
    assert!(t.contains("tips(own x>y)=3 at"), "{t}");

    // lineart: the line art line, its Blender settings, the outlines
    let t = s.ok("inspect", json!({"what": "lineart"}));
    assert!(t.contains("lineart Lines source=scene"), "{t}");
    assert!(
        t.contains("crease 140°") && t.contains("edges contour,crease"),
        "{t}"
    );
    assert!(
        t.contains("outline (inverted hull, every renderer): 0.05 ink=ink: Wall"),
        "{t}"
    );

    // reads combine with each other and with the per-object checks
    let t = s.ok("inspect", json!({"what": "lineart,bbox", "sel": "Wall"}));
    assert!(t.contains("lineart Lines") && t.contains("Wall bb="), "{t}");

    // tex: the generated star, its colour space and alpha use
    let t = s.ok("inspect", json!({"what": "tex", "sel": "Tri"}));
    assert!(t.contains("mat card base_tex"), "{t}");

    // help names every read; an unknown one lists them
    let t = s.ok("inspect", json!({"what": "help", "sel": "all"}));
    for w in [
        "keys:",
        "rot (frames=",
        "joints (frames=",
        "mesh:",
        "lineart:",
    ] {
        assert!(t.contains(w), "{w}: {t}");
    }
    let (t, err) = s.call("inspect", json!({"what": "fcurvez"}));
    assert!(
        err && t.contains("keys, rot, joints, mesh, planes, lineart"),
        "{t}"
    );
}
