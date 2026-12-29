//! Every kind of line, through `edit` as an agent does it: added, one key of it changed, taken out. None of it may touch
//! another line of the file.
use kiln_lang::keys::SHAPES;
use kiln_mcp::{Config, Server};
use serde_json::json;
use std::collections::BTreeSet;

const FILE: &str = "kiln 1
# top
scene all
render mode=fast res=320x180   # small
mat Red   base=#ff6600\t# brand
ramp Bands constant 0:0.2,0.2,0.2 0.5:1,1,1
mesh Box cube size=1
# the floor
obj Floor mesh=Box pos=0,0,-0.5 scale=9,9,1
obj  Ball mesh=Box pos=0,0,2   # drops
obj Rod mesh=Box pos=3,0,2
obj Rig pos=5,0,0
cam Cam lens=50 pos=0,-6,1
light Key area power=300 pos=0,0,4 # sun
# last
";

/// (lines it needs, the line, the change, how it is taken out)
const LINES: &[(&str, &str, &str, &str)] = &[
    (
        "",
        "timeline fps=24 frames=0..20",
        "timeline frames=0..30",
        "",
    ),
    ("", "world color=0.1,0.1,0.1", "world strength=2", ""),
    ("", "bloom strength=0.4", "bloom threshold=2", "rm bloom"),
    (
        "",
        "physics gravity=0,0,-1",
        "physics substeps=20",
        "rm physics",
    ),
    ("", "extra note \"a\"", "extra note \"b\"", "rm extra note"),
    (
        "",
        "ramp Two linear 0:0,0,0 1:1,1,1",
        "ramp Two linear 0:0,0,0 1:1,0,0",
        "rm ramp Two",
    ),
    (
        "",
        "mat Blue base=0,0,1",
        "mat Blue rough=0.2",
        "rm mat Blue",
    ),
    (
        "",
        "tex Star star points=5",
        "tex Star points=6",
        "rm tex Star",
    ),
    (
        "",
        "mesh Disc cylinder r=1",
        "mesh Disc r=2",
        "rm mesh Disc",
    ),
    (
        "",
        "obj New mesh=Box pos=1,1,3",
        "obj New mat=Red",
        "rm New",
    ),
    (
        "",
        "light Fill point power=20 pos=2,0,3",
        "light Fill power=30",
        "rm Fill",
    ),
    (
        "",
        "cam Two lens=35 pos=0,-9,1",
        "cam Two lens=85",
        "rm Two",
    ),
    (
        "",
        "skin Sk joints=Rod",
        "skin Sk joints=Rod,Ball",
        "rm skin Sk",
    ),
    (
        "clip Go",
        "track Go Rod.pos linear 0:3,0,2 9:3,0,3",
        "track Go Rod.pos linear 0:3,0,2 9:3,0,4",
        "rm track Go Rod.pos",
    ),
    ("", "clip Alone", "", "rm clip Alone"),
    (
        "",
        "shot one frames=0..9 cam=Cam",
        "shot one frames=0..8",
        "rm shot one",
    ),
    (
        "",
        "lineart Ink source=scene",
        "lineart Ink radius=0.01",
        "rm lineart Ink",
    ),
    ("", "tune Dive frames=3..9 spp=24", "tune Dive spp=32", "rm tune Dive"),
    (
        "",
        "geo Rod array inst=Ball count=3 step=1,0,0",
        "geo Rod array count=4",
        "rm geo Rod",
    ),
    (
        "",
        "comp glow glare type=bloom",
        "comp glow glare size=0.3",
        "rm comp glow",
    ),
    (
        "",
        "bone Rig.arm head=0,0,0 tail=0,0,1",
        "bone Rig.arm tail=0,0,2",
        "rm bone Rig.arm",
    ),
    (
        "bone Rig.arm head=0,0,0 tail=0,0,1",
        "pose Rig.arm rot=0,0,20",
        "pose Rig.arm rot=0,0,30",
        "rm pose Rig.arm",
    ),
    (
        "bone Rig.arm head=0,0,0 tail=0,0,1",
        "ik Rig.arm target=Ball",
        "ik Rig.arm chain=1",
        "rm ik Rig.arm",
    ),
    (
        "",
        "con Cam track_to target=Ball",
        "con Cam track_to target=Rod",
        "rm con Cam",
    ),
    (
        "",
        "code Set {\n  # in\n  n = 1\n  sphere(Dot, r=n, pos=[0, 0, 7])\n}",
        "",
        "rm code Set",
    ),
    (
        "obj Rain pos=0,0,5",
        "particles Rain rate=10 life=1 vel=0,0,-5",
        "particles Rain rate=20",
        "rm particles Rain",
    ),
    (
        "obj Fire pos=2,2,0",
        "smoke Fire fire=1 soot=0.3",
        "smoke Fire soot=0.6",
        "rm smoke Fire",
    ),
    (
        "obj Milk pos=2,2,0",
        "liquid Milk pour=0.1 what=milk",
        "liquid Milk pour=0.3",
        "rm liquid Milk",
    ),
    (
        "obj Sea",
        "water Sea wind=6",
        "water Sea color=ocean",
        "rm water Sea",
    ),
    (
        "water Sea wind=6",
        "wave Sea height=4",
        "wave Sea peel=-6",
        "rm wave Sea",
    ),
    (
        "water Sea wind=6",
        "float Ball on=Sea size=1",
        "float Ball lift=0.1",
        "rm float Ball",
    ),
    (
        "particles Rain pos=0,0,5 rate=10",
        "force Rain vortex strength=1",
        "force Rain vortex strength=2",
        "rm force Rain vortex",
    ),
    (
        "particles Rain pos=0,0,5 rate=10",
        "rule Rain size = 0.01*age",
        "rule Rain size = 0.02*age",
        "rm rule Rain size",
    ),
    (
        "",
        "move Cam orbit of=Ball by=60 frames=0..20",
        "move Cam orbit by=90",
        "rm move Cam orbit",
    ),
    ("", "body Ball active", "body Ball mass=2", "rm body Ball"),
    ("", "cloth Rod silk", "cloth Rod pin=top", "rm cloth Rod"),
    (
        "body Ball active",
        "joint Ball hinge at=0,0,2 axis=1,0,0",
        "joint Ball at=0,0,3",
        "rm joint Ball",
    ),
    (
        "strip A color=1,0,0 frames=0..20",
        "seq fps=24",
        "seq fps=30",
        "rm seq",
    ),
    (
        "",
        "strip B color=1,0,0 frames=0..20",
        "strip B color=0,1,0",
        "rm strip B",
    ),
    (
        "",
        "shader Grain(scale=4) { base = noise(obj, scale=scale) }",
        "shader Grain(scale=5) { base = noise(obj, scale=scale) }",
        "rm shader Grain",
    ),
    (
        "",
        "mat Bark { base = noise(obj, scale=4) } metal=0.1",
        "mat Bark rough=0.4",
        "rm mat Bark",
    ),
    (
        "",
        "paint Mud dirt on=Ball",
        "paint Mud amount=0.3",
        "rm paint Mud",
    ),
    (
        "strands Ball count=50 length=0.2",
        "strands Ball count=9 length=0.1 near=0,0,0,1",
        "strands Ball count=12 near=0,0,0,1",
        "rm strands Ball",
    ),
];

#[test]
fn every_kind_of_line_can_be_added_changed_and_removed() {
    // not lines of their own: `kiln 1`, the name, `render` (above), sound (needs a sound file)
    let mut left: BTreeSet<&str> = SHAPES.iter().map(|s| s.0).collect();
    for kw in ["kiln", "scene", "render", "sound"] {
        left.remove(kw);
    }
    let dir = std::env::temp_dir().join(format!("kiln-every-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("s.kiln");
    let mut wrong = vec![];
    for (needs, line, change, rm) in LINES {
        left.remove(line.split(' ').next().unwrap());
        std::fs::write(&f, FILE).unwrap();
        let _ = std::fs::remove_dir_all(dir.join(".kiln"));
        let _ = std::fs::remove_file(dir.join("PROJECT.kiln.md"));
        let mut s = Server::new(Config::stub(dir.clone(), 0));
        let (t, err) = s.call("scene", &json!({"open": "s.kiln"}));
        assert!(!err, "{t}");
        for (n, l) in [needs, line, change, rm]
            .into_iter()
            .enumerate()
            .filter(|x| !x.1.is_empty())
        {
            let was = std::fs::read_to_string(&f).unwrap();
            let (t, err) = s.call("edit", &json!({"kiln": l}));
            let now = std::fs::read_to_string(&f).unwrap();
            if err || !t.starts_with("ok rev") {
                wrong.push(format!("{l}: {t}"));
                break;
            }
            // the lines that are gone: none, or the one that was changed or removed
            let mut there: Vec<&str> = now.lines().collect();
            let gone: Vec<&str> = was
                .lines()
                .filter(|l| match there.iter().position(|x| x == l) {
                    Some(i) => {
                        there.remove(i);
                        false
                    }
                    None => true,
                })
                .collect();
            let may = if n < 2 { 0 } else { 1 };
            let block = (line.starts_with("code") || line.starts_with("strands")) && n == 3;
            if (gone.len() > may && !block) || (n >= 2 && gone.is_empty()) {
                wrong.push(format!("{l}: gone {gone:?}\n{now}"));
            }
            if n == 3 && now.contains(line.lines().next().unwrap()) {
                wrong.push(format!("{l}: still there\n{now}"));
            }
            // somebody adds a thing: an undo takes this line back and nothing of theirs, and a second one brings it again
            // (the same scene; a default that was not written may stand in the file now)
            let sorted = |t: &str| {
                let mut v: Vec<String> = kiln_lang::filetext::printed(t, "all").unwrap().lines().filter(|l| !l.contains("Theirs")).map(String::from).collect();
                v.sort();
                v
            };
            std::fs::write(&f, format!("{}\nobj Theirs pos=9,9,9 # theirs\n", now.trim_end())).unwrap();
            for (want, to) in [(&was, "undo"), (&now, "redo")] {
                let (t, err) = s.call("edit", &json!({"kiln": "undo"}));
                let got = std::fs::read_to_string(&f).unwrap();
                if err || !got.contains("obj Theirs pos=9,9,9 # theirs") || sorted(&got) != sorted(want) {
                    wrong.push(format!("{l}: {to}: {t}\nwanted\n{want}\ngot\n{got}"));
                }
            }
            s.call("edit", &json!({"kiln": "rm Theirs"}));
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    assert!(left.is_empty(), "no line for {left:?} in LINES");
}
