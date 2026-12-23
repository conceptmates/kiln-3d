//! Every rule: a scene where it fires, its fix applied makes it go away, and scenes where it must stay silent.
use kiln_check::{apply, check, Checker, Finding, Opts, Report, RULES};
use kiln_oracle::{Exposure, MeshCache};
use std::collections::BTreeSet;

/// A small scene with nothing to complain about.
const GOOD: &str = r#"kiln 1
scene good
timeline fps=24 frames=1..48
render mode=pt
world color=0.04,0.05,0.07
mat ground base=0.35,0.3,0.25 rough=0.8 x={"jolteon_shader":"rough=0.7+0.2*noise(pos*2);base=base*(0.8+0.4*noise(pos))"}
mat paint base=0.5,0.1,0.08 rough=0.4 bevel=0.01 x={"jolteon_shader":"rough=0.3+0.2*noise(pos*5)"}
mesh floor plane size=12
mesh box cube size=1
mesh ball sphere r=0.4 seg=128 rings=64
obj Floor mesh=floor mat=ground
obj Box mesh=box mat=paint pos=0,0,0.5 rot=0,0,20
obj Ball mesh=ball mat=paint pos=1.1,-0.3,0.4
light Key sun strength=3 temp=5000 angle=2 rot=50,0,-50
cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0
"#;

/// `GOOD` with whole lines replaced (matched by their first two words) or added.
fn scene(edit: &str) -> String {
    let mut t: Vec<String> = GOOD.lines().map(str::to_string).collect();
    let head = |l: &str| l.split(' ').take(2).collect::<Vec<_>>().join(" ");
    for e in edit.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let one = ["render", "world", "timeline", "bloom"]
            .iter()
            .any(|w| e.starts_with(w));
        let hit = t.iter().position(|l| {
            if one {
                l.split(' ').next() == e.split(' ').next()
            } else {
                !e.starts_with("track") && head(l) == head(e)
            }
        });
        match hit {
            Some(i) => t[i] = e.to_string(),
            None => t.push(e.to_string()),
        }
    }
    let clips: BTreeSet<String> = t
        .iter()
        .filter(|l| l.starts_with("track "))
        .map(|l| format!("clip {}", l.split(' ').nth(1).unwrap()))
        .collect();
    for c in clips {
        if !t.contains(&c) {
            t.push(c);
        }
    }
    // tracks come after their clip and objects
    t.sort_by_key(|l| l.starts_with("track "));
    t.join("\n") + "\n"
}

fn run(text: &str) -> (kiln_ir::Scene, Report) {
    let s = kiln_lang::parse(text).unwrap_or_else(|e| panic!("{e:?}\n{text}"));
    let r = check(&s, ".");
    (s, r)
}

fn find<'a>(r: &'a Report, rule: &str) -> Option<&'a Finding> {
    r.findings.iter().find(|f| f.rule == rule)
}

/// `(rule, edits that make it fire, words the first fix line must have, edits where it stays silent)`.
type Case = (&'static str, String, &'static str, Vec<String>);

/// `n` copies of `mesh` as `obj` lines from a position function.
fn copies(name: &str, mesh: &str, n: usize, f: impl Fn(usize) -> String) -> String {
    (0..n)
        .map(|i| format!("obj {name}{i} mesh={mesh} {}\n", f(i)))
        .collect()
}

fn cases() -> Vec<Case> {
    let s = |x: &str| x.to_string();
    let tree = "mat bark base=0.2,0.15,0.1 rough=0.9 bevel=0.002 x={\"jolteon_shader\":\"rough=0.9*noise(pos)\"}\nmesh Tree cone r1=0.3 r2=0.02 depth=1.4 verts=128 mat=bark\n";
    let row = |y: f32| {
        copies("Tree", "Tree", 8, move |i| {
            format!("pos={},{y},0.7", i as f32 * 1.1 - 3.8)
        })
    };
    let wild = |rot: bool| {
        copies("Tree", "Tree", 10, move |i| {
            let j = (i * i * 7 % 10) as f32 / 10.0;
            let t = if rot {
                format!(
                    " rot=0,0,{} scale={1},{1},{1}",
                    i * 77,
                    0.8 + 0.05 * i as f32
                )
            } else {
                String::new()
            };
            let z = if rot {
                0.7 * (0.8 + 0.05 * i as f32)
            } else {
                0.7
            };
            format!(
                "pos={},{},{z}{t}",
                i as f32 * 0.7 - 3.0 + j * 0.3,
                2.5 + j * 1.5
            )
        })
    };
    let leaf_line =
        "mat leaf base=0.1,0.3,0.05 rough=0.6 x={\"jolteon_shader\":\"rough=0.6*noise(pos)\"}";
    let leaves = |mat: &str| {
        let m = mat.to_string();
        format!(
            "mesh card plane size=0.3\n{}",
            copies("Leaf", "card", 9, move |i| {
                let j = (i * i * 7 % 10) as f32 / 10.0;
                format!(
                    "mat={m} pos={},{},{} rot={},0,{}",
                    i as f32 * 0.4 - 1.6 + j * 0.2,
                    0.6 + j,
                    0.4 + j,
                    40.0 + 40.0 * j,
                    i * 77
                )
            })
        )
    };
    let tail = |lag: i32| {
        let mut t = s("mesh seg cylinder r=0.08 depth=0.4 verts=128 mat=paint\n");
        for i in 0..4 {
            let p = if i == 0 {
                s("pos=-1.5,0,0.6 rot=90,0,0")
            } else {
                format!("parent=Seg{} pos=0,0,0.4", i - 1)
            };
            t += &format!("obj Seg{i} mesh=seg {p}\n");
            let l = lag * i;
            t += &format!(
                "track Wag Seg{i}.rot cubic 1:0,0,0/0,0,0/0,0,0 {}:0,0,0/0,25,0/0,0,0 {}:0,0,0/0,-25,0/0,0,0 48:0,0,0/0,0,0/0,0,0\n",
                13 + l,
                31 + l
            );
        }
        "clip Wag\n".to_string() + &t
    };
    vec![
        (
            "flat-light",
            s("light Key sun strength=0.01 angle=2 rot=50,0,-50\nworld color=0.5,0.5,0.5"),
            "light Key strength=",
            vec![s("render mode=pt\nmat paint base=1,1,1 emit=1,0.9,0.8 emit_strength=20"), s("extra style \"misty\"\nworld color=0.8,0.8,0.8 strength=2")],
        ),
        (
            "light-level",
            s("light Key area power=5000 size=1 pos=-8,-6,6 rot=60,0,-50\nworld color=0.0004,0.0004,0.0004\nlight Key point power=1.5 radius=0.2 temp=5000 pos=-3,-3,4"),
            "light Key power=",
            vec![s("render mode=pt exposure=3\nlight Key sun strength=0.4 temp=5000 angle=2 rot=50,0,-50")],
        ),
        (
            "key-axis",
            s("light Key area power=900 temp=5000 size=1 pos=0.6,-6.2,2.3 rot=75,0,0"),
            "light Key pos=",
            vec![s("light Key area power=900 temp=5000 size=1 pos=-4,-4,4 rot=55,0,-45")],
        ),
        (
            "weak-sun",
            s("world color=0.5,0.6,0.8"),
            "world strength=",
            vec![s("extra style \"overcast\"\nworld color=0.5,0.6,0.8"), s("world color=0.1,0.12,0.16")],
        ),
        (
            "no-key",
            s("light Key area power=400 temp=5000 size=1 pos=-4,-2,3 rot=60,0,-65\nlight B area power=400 temp=5600 size=1 pos=4,-2,3 rot=60,0,65\nlight C area power=900 temp=4500 size=1 pos=0,4,3 rot=-60,0,0"),
            "power=",
            vec![s("light Key area power=900 temp=5000 size=1 pos=-4,-2,3 rot=60,0,-65\nlight B area power=90 temp=5600 size=1 pos=4,-2,3 rot=60,0,65\nlight C area power=60 temp=4500 size=1 pos=0,-1,5 rot=10,0,0")],
        ),
        (
            // two lamps alike, left and right in front
            "no-key",
            s("light Key area power=600 temp=5000 size=1 pos=-4,-4,3 rot=62,0,-45\nlight B area power=600 temp=5000 size=1 pos=4,-4,3 rot=62,0,45"),
            "power=",
            vec![
                s("light Key area power=600 temp=5000 size=1 pos=-4,-4,3 rot=62,0,-45\nlight B area power=200 temp=5000 size=1 pos=4,-4,3 rot=62,0,45"),
                s("light Key area power=600 color=1,0.3,0.1 size=1 pos=-4,-4,3 rot=62,0,-45\nlight B area power=600 color=0.1,0.4,1 size=1 pos=4,-4,3 rot=62,0,45"),
                s("light Key area power=600 temp=5000 size=1 pos=-4,-4,3 rot=62,0,-45\nlight B area power=600 temp=5000 size=1 pos=4,4,3 rot=-62,0,-45"),
            ],
        ),
        (
            "two-suns",
            s("light Two sun strength=2 angle=2 temp=6000 rot=50,0,60"),
            "light Two hide=on",
            vec![s("light Two sun strength=0.4 angle=2 temp=6000 rot=50,0,60"), s("light Two sun strength=2 angle=2 temp=6000 shadow=off rot=50,0,60")],
        ),
        (
            "hard-shadow",
            s("light Key sun strength=3 temp=5000 angle=0 rot=50,0,-50"),
            "light Key angle=",
            vec![s("extra style \"shadow\"\nlight Key sun strength=3 temp=5000 angle=0 rot=50,0,-50")],
        ),
        (
            "one-colour",
            s("light Key sun strength=3 angle=2 rot=50,0,-50\nworld color=0.05,0.05,0.05"),
            "light Key temp=",
            vec![s("light Key sun strength=3 color=1,0.2,0.1 angle=2 rot=50,0,-50\nworld color=0.05,0.05,0.05")],
        ),
        (
            "dead-lamp",
            s("render mode=fast\nmat glow base=1,1,1 emit=1,0.7,0.4 emit_strength=8\nmesh bulb sphere r=0.15 seg=128 rings=64 mat=glow\nobj Bulb mesh=bulb pos=-1.2,-0.8,0.16"),
            "light BulbLight point power=",
            vec![s("render mode=pt\nmat glow base=1,1,1 emit=1,0.7,0.4 emit_strength=8\nmesh bulb sphere r=0.15 seg=128 rings=64 mat=glow\nobj Bulb mesh=bulb pos=-1.2,-0.8,0.16")],
        ),
        (
            "buried-lamp",
            s("mesh pole cylinder r=0.06 depth=4 mat=paint\nobj Pole mesh=pole pos=-1,1,2\nlight Lamp point power=200 radius=0.03 pos=-1,1,3.9"),
            "light Lamp pos=-1,1,4.0",
            vec![
                s("mesh pole cylinder r=0.06 depth=4 mat=paint\nobj Pole mesh=pole pos=-1,1,2\nlight Lamp point power=200 radius=0.03 pos=-1,1,4.2"),
                // a bulb and a box that casts no shadow let it out
                s("mat glow base=1,1,1 emit=1,0.7,0.4 emit_strength=8\nmesh bulb sphere r=0.06 seg=128 rings=64 mat=glow\nobj Bulb mesh=bulb pos=-1,-1,2\nlight Lamp point power=200 radius=0.03 pos=-1,-1,2"),
                s("mesh pole cylinder r=0.06 depth=4 mat=paint\nobj Pole mesh=pole pos=-1,1,2 shadow=off\nlight Lamp point power=200 radius=0.03 pos=-1,1,3.9"),
                // a room is no housing
                s("mesh room cube size=11 mat=paint\nobj Room mesh=room pos=0,0,5.4\nlight Lamp point power=200 radius=0.03 pos=-1,1,3.9"),
            ],
        ),
        (
            "focus-miss",
            s("cam Cam lens=85 fstop=1.4 focus=2 pos=0.5,-9,2 rot=80,0,0"),
            "cam Cam focus=",
            vec![s("cam Cam lens=85 fstop=1.4 focus=9 pos=0.5,-9,2 rot=80,0,0"), s("cam Cam lens=85 fstop=1.4 focus=2 focus_obj=Floor pos=0.5,-9,2 rot=80,0,0")],
        ),
        (
            "miniature",
            s("mesh floor plane size=4000\nobj Box mesh=box mat=paint pos=0,0,5 scale=10,10,10\nobj Ball mesh=ball mat=paint pos=40,400,20 scale=50,50,50\ncam Cam lens=50 fstop=0.2 focus=70 pos=5,-70,12 rot=84,0,0"),
            "cam Cam fstop=",
            vec![s("mesh floor plane size=4000\nobj Box mesh=box mat=paint pos=0,0,5 scale=10,10,10\ncam Cam lens=50 fstop=8 focus=70 pos=5,-70,12 rot=84,0,0")],
        ),
        (
            "no-blur",
            s("track Fly Ball.pos cubic 1:0,0,0/-3,-0.3,0.4/6,0,0 24:6,0,0/3,-0.3,0.4/0,0,0"),
            "render shutter=0.5",
            vec![
                s("track Fly Ball.pos cubic 1:0,0,0/1,-0.3,0.4/0,0,0 48:0,0,0/1.2,-0.3,0.4/0,0,0"),
                s("extra look \"toon\"\ntrack Fly Ball.pos cubic 1:0,0,0/-3,-0.3,0.4/6,0,0 24:6,0,0/3,-0.3,0.4/0,0,0"),
            ],
        ),
        (
            "long-blur",
            s("render mode=pt shutter=1.5\ntrack Fly Ball.pos cubic 1:0,0,0/-3,-0.3,0.4/6,0,0 24:6,0,0/3,-0.3,0.4/0,0,0"),
            "render shutter=0.5",
            vec![s("render mode=pt shutter=0.5\ntrack Fly Ball.pos cubic 1:0,0,0/-3,-0.3,0.4/6,0,0 24:6,0,0/3,-0.3,0.4/0,0,0")],
        ),
        (
            "strong-finish",
            s("bloom strength=2.5 threshold=0.1\ncomp Edge lens dispersion=0.2"),
            "bloom strength=0.3",
            vec![s("bloom strength=0.3 threshold=1\ncomp Edge lens dispersion=0.01")],
        ),
        (
            "tex-scale",
            s("mat ground base=1,1,1 rough=0.8 base_tex=\"wood.png\" normal_tex=\"wood_n.png\" x={\"jolteon_shader\":\"rough=0.8*noise(pos)\"}"),
            "mat ground base_tex_xf=0,0,0,6,6",
            vec![
                s("mat ground base=1,1,1 rough=0.8 base_tex=\"wood.png\" base_tex_xf=0,0,0,6,6"),
                s("mat skybox base=1,1,1 rough=0.8 base_tex=\"sky.png\"\nobj Floor mesh=floor mat=skybox"),
            ],
        ),
        (
            "flat-rough",
            s("mat ground base=0.35,0.3,0.25 rough=0.4"),
            "mat ground vary=1",
            vec![
                s("mat ground base=0.35,0.3,0.25 rough=0.4 vary=0.5"),
                s("render mode=blender\nmat ground base=0.35,0.3,0.25 rough=0.4"),
                s("extra style \"clay\"\nmat ground base=0.35,0.3,0.25 rough=0.4"),
                // too dull to show it
                s("mat ground base=0.35,0.3,0.25 rough=0.9"),
            ],
        ),
        (
            "flat-colour",
            s("mat ground base=0.35,0.3,0.25 rough=0.9"),
            "mat ground x={\"jolteon_shader\":\"base=",
            vec![s("mat ground base=0.35,0.3,0.25 rough=0.9 base_tex=\"wood.png\""), s("mat ground base=0.35,0.3,0.25 rough=0.3")],
        ),
        (
            "same-colour",
            format!("render mode=fast\n{tree}{}", wild(true)),
            "base=base*",
            vec![format!("render mode=fast\n{tree}{}", copies("Bolt", "box", 8, |i| format!("mat=bark scale=0.2,0.2,0.2 pos={},2,0.1", i as f32 * 1.1 - 3.8)))],
        ),
        (
            "pure-colour",
            s("mat paint base=0,0,0 rough=0.4 bevel=0.01 x={\"jolteon_shader\":\"rough=0.3+0.2*noise(pos*5)\"}"),
            "mat paint base=0.03,0.03,0.03",
            vec![s("mat paint base=1,1,1 metal=1 rough=0.4 bevel=0.01"), s("mat paint base=0.02,0.02,0.02 rough=0.4 bevel=0.01")],
        ),
        (
            "half-metal",
            s("mat paint base=0.5,0.5,0.5 metal=0.6 rough=0.4 bevel=0.01"),
            "mat paint metal=1",
            vec![s("mat paint base=0.5,0.5,0.5 metal=0.6 clearcoat=1 rough=0.4 bevel=0.01"), s("mat paint base=0.5,0.5,0.5 metal=1 rough=0.4 bevel=0.01")],
        ),
        (
            "floats",
            s("obj Box mesh=box mat=paint pos=0,0,0.62 rot=0,0,20"),
            "obj Box pos+=0,0,-0.12",
            vec![
                // parts of a figure set into each other
                s("obj Ball mesh=ball mat=paint pos=0.1,-0.4,0.9"),
                s("mesh kite cube size=1 mat=paint\nobj Box mesh=box mat=paint pos=0,0,0.5\nobj Kite mesh=kite pos=-1.6,0,0.8"),
                // a shade on a stand
                s("mesh pole cylinder r=0.05 depth=1 verts=128 mat=paint\nobj Pole mesh=pole pos=0,0,0.5\nobj Box mesh=box mat=paint scale=0.6,0.6,0.4 pos=0,0,0.95"),
            ],
        ),
        (
            "ink-covers",
            s("mat ink base=0.05,0.03,0.05 unlit=on\nobj Box mesh=box mat=paint pos=0,0,0.5 rot=0,0,20 outline=0.01 ink=ink"),
            "mat ink cull=on",
            vec![s("mat ink base=0.05,0.03,0.05 unlit=on cull=on\nobj Box mesh=box mat=paint pos=0,0,0.5 rot=0,0,20 outline=0.01 ink=ink")],
        ),
        (
            "clones",
            format!("{tree}{}", wild(false)),
            "rot+=0,0,",
            vec![format!("{tree}{}", wild(true))],
        ),
        (
            "even-spacing",
            format!("{tree}{}", row(2.0)),
            " pos+=",
            vec![format!("{tree}{}", wild(false)), copies("Post", "box", 8, |i| format!("mat=paint scale=0.2,0.2,0.2 pos={},2,0.1", i as f32 * 1.1 - 3.8))],
        ),
        (
            "razor-edge",
            s("mat paint base=0.5,0.1,0.08 rough=0.4 x={\"jolteon_shader\":\"rough=0.3+0.2*noise(pos*5)\"}"),
            "mat paint bevel=0.02",
            vec![
                s("render mode=fast\nmat paint base=0.5,0.1,0.08 rough=0.4"),
                s("mat paint base=0.5,0.1,0.08 rough=0.4\nobj Box mesh=ball mat=paint pos=0,0,0.4"),
            ],
        ),
        (
            "facets",
            s("mesh ball sphere r=0.4 seg=16 rings=8"),
            "mesh ball seg=",
            vec![s("mesh ball sphere r=0.4 seg=6 rings=4"), s("mesh ball sphere r=0.02 seg=16 rings=8\nobj Ball mesh=ball mat=paint pos=1.1,-0.3,0.02")],
        ),
        ("in-sync", tail(0), "track Wag Seg1.rot cubic", vec![tail(3)]),
        (
            "linear-keys",
            s("track Move Ball.pos linear 6:0.8,-0.3,0.4 20:1.6,-0.3,0.4 40:1,-0.3,0.4"),
            "track Move Ball.pos cubic",
            vec![
                s("track Move Ball.pos linear 1:0.8,-0.3,0.4 48:1.6,-0.3,0.4"),
                s("obj Wheel mesh=ball mat=paint pos=1.1,-0.3,0.4\ntrack Move Wheel.rot linear 6:0,0,0 20:0,90,0 40:0,360,0"),
            ],
        ),
        (
            "speed-jump",
            {
                let k: Vec<String> = (0..12)
                    .map(|i| format!("{}:{},-0.3,{}", 1 + i * 2, 0.9 + 0.03 * i as f32, if i == 6 { 1.6 } else { 0.4 }))
                    .collect();
                format!("track Move Ball.pos linear {}", k.join(" "))
            },
            "track Move Ball.pos linear 1:0.9,-0.3,0.4",
            vec![{
                let k: Vec<String> = (0..12)
                    .map(|i| format!("{}:{},-0.3,{}", 1 + i * 2, 0.9 + 0.03 * i as f32, 0.4 + 0.3 * (i as f32 * 0.9).sin().abs()))
                    .collect();
                format!("track Move Ball.pos linear {}", k.join(" "))
            }],
        ),
        (
            "dark-leaves",
            format!("{leaf_line}\n{}", leaves("leaf")),
            "mat leaf translucency=0.4",
            vec![
                // a solid crown
                format!("{leaf_line}\nobj Crown mesh=ball mat=leaf pos=-1.2,0,0.4"),
                format!("mesh card plane size=0.3\nmat metalplate base=0.1,0.3,0.05 rough=0.6 bevel=0.01\n{}", copies("Tile", "card", 5, |i| format!("mat=metalplate pos={},0.6,0.8 rot=70,0,0", i as f32 * 0.5 - 1.0))),
            ],
        ),
        (
            "hard-skin",
            s("mat skin base=0.8,0.5,0.38 rough=0.45 x={\"jolteon_shader\":\"rough=0.4+0.2*noise(pos*9)\"}\nmat wax base=0.8,0.75,0.6 rough=0.4\nobj Ball mesh=ball mat=skin pos=1.1,-0.3,0.4\nobj Box mesh=ball mat=wax pos=0,0,0.4"),
            "mat wax subsurface=1 subsurface_radius=",
            vec![
                s("mat skin base=0.8,0.5,0.38 rough=0.45 subsurface=1\nobj Ball mesh=ball mat=skin pos=1.1,-0.3,0.4"),
                // a car body, a clock hand
                s("mat body base=0.8,0.5,0.38 rough=0.45\nmat hand base=0.8,0.5,0.38 metal=1\nobj Ball mesh=ball mat=body pos=1.1,-0.3,0.4"),
            ],
        ),
    ]
}

#[test]
fn good_scene_is_silent() {
    let (_, r) = run(GOOD);
    assert_eq!(r.findings, vec![], "{}", r.text());
}

/// Each rule fires on its scene; applying what it offers makes it go away; the counter-examples stay silent.
#[test]
fn rules_fire_fix_and_stay_silent() {
    let mut bad = vec![];
    for (rule, edit, want, silent) in cases() {
        let text = scene(&edit);
        let (s, r) = run(&text);
        let Some(f) = find(&r, rule) else {
            bad.push(format!("{rule}: silent on its scene\n{}", r.text()));
            continue;
        };
        if !f.fix.iter().any(|l| l.contains(want)) {
            bad.push(format!("{rule}: fix {:?} lacks {want}", f.fix));
        }
        match apply(&s, &f.fix) {
            Err(e) => bad.push(format!("{rule}: fix fails: {e}\n{:?}", f.fix)),
            Ok(t) => {
                if let Some(x) = find(&check(&t, "."), rule) {
                    bad.push(format!(
                        "{rule}: still fires after its fix: {x:?}\nfirst {:?}",
                        f.fix
                    ));
                }
            }
        }
        for (i, q) in silent.iter().enumerate() {
            let (_, r) = run(&scene(q));
            if let Some(x) = find(&r, rule) {
                bad.push(format!("{rule}: false alarm {i}: {x:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

/// A body of fog, a holdout and a shadow catcher have no surface in the picture: no rule about surfaces names them.
#[test]
fn what_is_never_drawn_is_not_judged() {
    let ball = |mat: &str, obj: &str| {
        let edit = format!("mat odd base=1,1,1 rough=0.5 metal=0.5{mat}\nmesh ball sphere r=0.4 seg=16 rings=8\nobj Ball mesh=ball mat=odd pos=1.1,-0.3,0.4{obj}");
        let (_, r) = run(&scene(&edit));
        let names = |f: &&Finding| f.names.iter().any(|n| n == "Ball" || n == "odd");
        r.findings.iter().filter(names).map(|f| f.rule).collect::<Vec<_>>()
    };
    let drawn = ball("", "");
    assert!(drawn.contains(&"facets") && drawn.len() > 1, "{drawn:?}");
    for (mat, obj) in [(" volume=0.25 volume_soft=1", ""), ("", " holdout=on"), ("", " shadow_catcher=on")] {
        assert_eq!(ball(mat, obj), Vec::<&str>::new(), "{mat}{obj}");
    }
}

/// Rules without a line in `cases` have their own test here.
#[test]
fn every_rule_has_a_test() {
    let have: BTreeSet<&str> = cases()
        .iter()
        .map(|c| c.0)
        .chain(["clipped", "sun-vs-sky", "simple-object", "bare-material", "same-stone"])
        .collect();
    let all: BTreeSet<&str> = RULES.iter().map(|r| r.id).collect();
    assert_eq!(have, all);
}

fn preview(clip: f64, crush: f64) -> Exposure {
    Exposure {
        mean: 0.4,
        p5: 0.0,
        p50: 0.4,
        p95: 0.5,
        clip,
        crush,
        n: 1000,
    }
}

#[test]
fn clipped_reads_a_preview_and_never_renders() {
    let s = kiln_lang::parse(GOOD).unwrap();
    let mut c = Checker::default();
    let mut go = |p: Option<&Exposure>| {
        let r = c.check(
            &s,
            &mut MeshCache::new("."),
            Opts {
                preview: p,
                ..Default::default()
            },
        );
        find(&r, "clipped").map(|f| f.fix[0].clone())
    };
    assert_eq!(go(None), None);
    assert_eq!(go(Some(&preview(1.0, 10.0))), None);
    assert_eq!(
        go(Some(&preview(9.0, 0.0))).unwrap(),
        "render exposure=-0.7"
    );
    assert_eq!(go(Some(&preview(0.0, 60.0))).unwrap(), "render exposure=1");
}

/// A Radiance HDR with one hot spot at azimuth 90 degrees.
#[test]
fn sun_vs_sky_reads_the_hdri() {
    let dir = std::env::temp_dir().join(format!("kiln-check-sky-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (32usize, 16usize);
    let mut f = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {h} +X {w}\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            // 0.5 grey; the sun texel is 0.5 * 2^12
            let e = if (x, y) == (8, 4) { 140 } else { 128 };
            f.extend([128, 128, 128, e]);
        }
    }
    std::fs::write(dir.join("sky.hdr"), f).unwrap();
    let go = |rot: &str| {
        let t = scene(&format!(
            "world hdri=\"sky.hdr\"\nlight Key sun strength=3 temp=5000 angle=2 rot={rot}"
        ));
        let s = kiln_lang::parse(&t).unwrap();
        (s.clone(), check(&s, &dir))
    };
    let (s, r) = go("50,0,-50");
    let f = find(&r, "sun-vs-sky")
        .unwrap_or_else(|| panic!("{}", r.text()))
        .clone();
    let t = apply(&s, &f.fix).unwrap();
    assert_eq!(find(&check(&t, &dir), "sun-vs-sky"), None, "{:?}", f.fix);
    // the sun stands at +y, 45 degrees up: a lamp from there shines towards -y
    let k = t.objects.iter().find(|o| o.name == "Key").unwrap().xf.rot;
    assert!(
        (k[2].to_degrees().abs() - 174.0).abs() < 12.0 && (k[0].to_degrees() - 50.0).abs() < 12.0,
        "{k:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn styles_switch_rules_off() {
    let bad = scene("mat ground base=1,1,1 rough=0.8\nmat paint base=0,0,0 metal=0.5 rough=0.4\nlight Key sun strength=0.01 angle=0 rot=50,0,-50\nworld color=0.5,0.5,0.5");
    let ids = |extra: &str| -> Vec<&str> {
        run(&format!("{bad}{extra}"))
            .1
            .findings
            .iter()
            .map(|f| f.rule)
            .collect()
    };
    let real = ids("");
    for r in [
        "flat-light",
        "pure-colour",
        "half-metal",
        "flat-rough",
        "razor-edge",
    ] {
        assert!(real.contains(&r), "{r}: {real:?}");
    }
    assert_eq!(ids("extra style \"clay\"\n"), ["flat-light", "razor-edge"]);
    assert_eq!(ids("extra style \"toon\"\n"), ["flat-light"]);
    assert_eq!(ids("extra style \"blueprint\"\n"), Vec::<&str>::new());
}

#[test]
fn ignore_list_stays_in_the_file() {
    let t = scene("mesh ball sphere r=0.4 seg=16 rings=8\nmat ground base=0.35,0.3,0.25 rough=0.8");
    let (s, r) = run(&t);
    assert_eq!(r.findings.len(), 2, "{}", r.text());
    let line = kiln_check::ignore_line(&s, &r, "1").unwrap();
    let s = apply(&s, &[line]).unwrap();
    let s = kiln_lang::parse(&kiln_lang::print(&s)).unwrap();
    let q = check(&s, ".");
    assert_eq!((q.findings.len(), q.ignored), (1, 1));
    assert_eq!(q.findings[0], r.findings[1]);
}

/// Every offered fix at once: one transaction, nothing left but what a second look may add.
#[test]
fn all_fixes_are_one_change() {
    let t = scene("mesh ball sphere r=0.4 seg=16 rings=8\nmat ground base=0.35,0.3,0.25 rough=0.8\nmat paint base=0,0,0 metal=0.5 rough=0.4\nlight Key sun strength=3 angle=0 rot=50,0,-50\nrender mode=pt");
    let (s, r) = run(&t);
    assert!(r.findings.len() >= 5, "{}", r.text());
    let all: Vec<&Finding> = r.findings.iter().collect();
    let fixed = apply(&s, &kiln_check::lines(&all)).unwrap();
    let left = check(&fixed, ".");
    assert!(left.findings.is_empty(), "{}", left.text());
}

const SEAT: &str = r#"mesh Slab cube size=1
mesh Leg cylinder r=0.02 depth=0.1 verts=64
mat Cloth base=0.3,0.35,0.4 rough=0.9
mat ground base=0.35,0.3,0.25 rough=0.8 x={"jolteon_shader":"rough=0.7;base=base*noise(pos)"}
obj Armchair_Base mesh=Slab mat=Cloth pos=0,-1,0.3 scale=0.8,0.8,0.4 rot=0,0,30
obj Armchair_Back mesh=Slab mat=Cloth pos=-0.175,-0.697,0.6 scale=0.8,0.15,0.9 rot=0,0,30
obj Armchair_Leg mesh=Leg mat=Cloth pos=0.3,-1.2,0.05
obj Pillow mesh=Slab mat=Cloth pos=0,-1,0.6 scale=0.4,0.4,0.15 rot=0,0,30
"#;

/// A plain chair is offered a library chair: same place, same way round, its cushion goes along; not in `fix=all`.
#[test]
fn simple_object_offers_a_library_model() {
    let (s, r) = run(&scene(SEAT));
    let f = find(&r, "simple-object").unwrap_or_else(|| panic!("{}", r.text()));
    assert!(
        f.swap && f.fix[0].starts_with("add asset=polyhaven:"),
        "{f:?}"
    );
    assert!(
        f.fix[0].contains("arm_chair") || f.fix[0].contains("ArmChair"),
        "{f:?}"
    );
    assert!(f.fix[0].contains(" rot=0,0,30"), "{f:?}");
    assert_eq!(
        f.fix[1],
        "rm Armchair_Back Armchair_Base Armchair_Leg Pillow"
    );
    let all = kiln_check::pick(&r, "all").unwrap();
    assert!(all.iter().all(|f| !f.swap), "{all:?}");
    assert_eq!(kiln_check::pick(&r, "simple-object").unwrap(), [f]);
    let left = apply(&s, &f.fix[1..]).unwrap();
    assert!(find(&check(&left, "."), "simple-object").is_none());

    // boxes with a cloth map are still boxes
    let tex = SEAT.replace("rough=0.9", "rough=0.9 base_tex=\"cloth.png\"");
    assert!(find(&run(&scene(&tex)).1, "simple-object").is_some());
    // silent: it moves, something else hangs on it, another look, another thing
    let moves =
        format!("{SEAT}clip Move\ntrack Move Armchair_Base.pos linear 1:0,-1,0.3 48:1,-1,0.3\n");
    let hangs = format!("{SEAT}light Reading point power=5 parent=Armchair_Base pos=0,0,1\n");
    let clay = format!("{SEAT}extra style \"clay\"\n");
    let robot = SEAT.replace("Armchair", "Robot");
    for (i, q) in [moves, hangs, clay, robot].iter().enumerate() {
        let (_, r) = run(&scene(q));
        assert!(find(&r, "simple-object").is_none(), "{i}: {}", r.text());
    }
}

/// Leaves, stalk, soil and pot are one plant; leaves without a pot are not.
#[test]
fn a_plant_is_one_thing() {
    let leaf = copies("Leaf", "Slab", 12, |i| {
        let a = i as f32 * 2.4;
        format!(
            "mat=Green pos={:.2},{:.2},{:.2} scale=0.22,0.12,0.005 rot=0,20,{}",
            0.12 * a.cos(),
            -1.0 + 0.12 * a.sin(),
            0.5 + 0.08 * i as f32,
            i * 137
        )
    });
    let plant = format!("mesh Slab cube size=1\nmesh Pot cylinder r=0.18 depth=0.35 verts=96\nmesh Stalk cylinder r=0.02 depth=1.2 verts=32\nmat Green base=0.05,0.15,0.03 rough=0.5\n{leaf}obj Trunk mesh=Stalk mat=Green pos=0,-1,0.9\n");
    let potted = format!("{plant}obj Pot1 mesh=Pot mat=Green pos=0,-1,0.175\n");
    let (_, r) = run(&scene(&potted));
    let f = find(&r, "simple-object").unwrap_or_else(|| panic!("{}", r.text()));
    assert!(
        f.fix[0].contains("potted_plant_") && f.fix[0].contains("at=0,-1,0"),
        "{f:?}"
    );
    assert_eq!(f.fix[1].split(' ').count(), 1 + 12 + 2, "{f:?}");
    let (_, r) = run(&scene(&plant));
    assert!(find(&r, "simple-object").is_none(), "{}", r.text());
}

/// Named materials get library maps in their own colour; mapped, metal and flat-by-nature ones don't.
#[test]
fn bare_material_offers_library_maps() {
    let sc = |name: &str, more: &str| {
        scene(&format!("mat {name} base=0.3,0.2,0.09 rough=0.6 {more}\nobj Box mesh=box mat={name} pos=0,0,0.5 rot=0,0,20"))
    };
    let hit = |t: &str| find(&run(t).1, "bare-material").cloned();
    let oak = hit(&sc("OakTop", "")).expect("oak");
    assert!(!oak.swap && oak.fix.len() == 1, "{oak:?}");
    assert!(
        oak.fix[0].starts_with("mat OakTop tex=polyhaven:oak_veneer_01 base=0.836,"),
        "{oak:?}"
    );
    // cloth keeps its colour and takes the weave only
    let sofa = hit(&sc("SofaFabric", "")).expect("cloth");
    assert!(sofa.fix[0].ends_with("base=0.3,0.2,0.09"), "{sofa:?}");
    assert!(
        sofa.fix[1].starts_with("mat SofaFabric base_tex= x={")
            && sofa.fix[1].contains("base=base*"),
        "{sofa:?}"
    );
    // a weave in one flat colour still looks like painted board: the pilot's rug
    let rug = hit(&sc("Rug", "normal_tex=\"a.png\" mr_tex=\"b.png\"")).expect("rug");
    assert!(rug.fix.len() == 1 && rug.fix[0].contains("base=base*"));
    // the thing's name counts when the material's says nothing
    let by_thing = scene("mat m1 base=0.3,0.2,0.09 rough=0.6\nobj Rug mesh=box mat=m1 pos=0,0,0.5 rot=0,0,20\nobj Box mesh=box mat=paint pos=0,3,0.5");
    assert!(hit(&by_thing).expect("rug").fix[0].contains("wool_boucle"));
    // gloss that varies (the realistic look adds it to every new material) is no colour
    let noisy = "x={\"jolteon_shader\":\"rough=rough*noise(pos*6)\"}";
    assert!(hit(&sc("OakTop", noisy)).is_some());
    let mug = hit(&sc("CeramicWhite", "")).expect("glaze");
    assert!(
        mug.fix[0].contains("base=0.3,0.2,0.09") && mug.fix[0].contains("clearcoat=0.7"),
        "{mug:?}"
    );
    assert_eq!(mug.fix[1], "mat CeramicWhite base_tex=");
    // a glowing shade becomes linen the lamp shines through
    let lit = format!(
        "{}\nlight Bulb point power=20 pos=0,0,0.5\n",
        sc("LampShade", "emit=1,0.6,0.3 emit_strength=1.5")
    );
    let shade = hit(&lit).expect("shade");
    assert!(
        shade.fix[0].contains("rough_linen")
            && shade.fix[0].contains("translucency=0.5 emit_strength=0.45"),
        "{shade:?}"
    );
    for (name, more) in [
        ("Paint", ""),
        (
            "Rug",
            "normal_tex=\"a.png\" x={\"jolteon_shader\":\"base=base*(0.8+0.4*noise(pos*9))\"}",
        ),
        ("OakTop", "base_tex=\"a.png\""),
        ("OakTop", "metal=1"),
        ("CeramicWhite", "clearcoat=0.5"),
    ] {
        assert!(hit(&sc(name, more)).is_none(), "{name} {more}");
    }
}

/// A scene that is too dark gets a number for its lamp, unless its name says that it is meant to be dark.
#[test]
fn a_dark_scene_is_named_unless_it_is_night() {
    let dim = "world color=0,0,0\nlight Key area power=1 size=1 pos=2,-3,3 rot=45,0,35";
    let (s, r) = run(&scene(dim));
    let f = find(&r, "light-level").expect("too dark");
    assert!(
        f.fix.len() == 1 && f.fix[0].starts_with("light Key power="),
        "{f:?}"
    );
    assert!(find(&check(&apply(&s, &f.fix).unwrap(), "."), "light-level").is_none());
    for (name, dark) in [
        ("night_room", true),
        ("DarkForest", true),
        ("low_key", true),
        ("basement_horror", true),
        ("knight", false),
        ("DarkOakTable", false),
        ("CandleHolder", false),
    ] {
        let mut s = s.clone();
        s.name = name.into();
        assert_eq!(
            find(&check(&s, "."), "light-level").is_none(),
            dark,
            "{name}"
        );
    }
}

/// `fix=all` changes small numbers of materials and edges; a lamp, a place, a turn, a pattern or a model needs its name.
#[test]
fn fix_all_leaves_choices_alone() {
    const SMALL: &[&str] = &[
        "dark-leaves",
        "flat-rough",
        "hard-skin",
        "razor-edge",
        "facets",
        "pure-colour",
    ];
    let mut seen = 0;
    for (rule, edit, _, _) in cases() {
        let (_, r) = run(&scene(&edit));
        for f in kiln_check::pick(&r, "all").unwrap() {
            assert!(
                f.does().is_none() && SMALL.contains(&f.rule),
                "{rule}: {f:?}"
            );
            seen += 1;
        }
    }
    assert!(seen >= 4, "{seen}");
}

/// Every number the list shows can be picked, and it stays short however much is wrong.
#[test]
fn a_long_list_names_the_rest() {
    let (_, r) = run(&scene(&format!("{SEAT}mesh ball sphere r=0.4 seg=16 rings=8\nmat paint base=0,0,0 metal=0.5 rough=0.4\nlight Key sun strength=3 angle=0 rot=50,0,-50")));
    let t = r.text();
    assert!(kiln_check::tokens(&t) <= kiln_check::MAX_TOKENS, "{t}");
    assert!(
        r.listed() == r.findings.len().min(10) && r.listed() >= 6,
        "{t}"
    );
}

/// `cargo test -p kiln-check --test rules rule_table -- --ignored --nocapture`: the table in docs/CHECK.md.
#[test]
#[ignore]
fn rule_table() {
    let cell = |t: &str| {
        let c: String = t.chars().take(110).collect();
        c.replace('|', "/") + if c.len() < t.len() { "…" } else { "" }
    };
    for (rule, edit, _, _) in cases() {
        let (_, r) = run(&scene(&edit));
        let what = RULES.iter().find(|x| x.id == rule).map_or("", |x| x.what);
        if let Some(f) = find(&r, rule) {
            println!(
                "| `{rule}` | {what} | {} | `{}` |",
                cell(&f.why),
                cell(&f.fix[0])
            );
        }
    }
}

/// Without names the shape tells: `Object.017` can still look like a chair. A question, never part of `fix=all`.
#[test]
fn shapes_without_names_are_guessed() {
    let parts = |list: &[[f32; 6]]| -> String {
        let mut t = String::from("mat Grey base=0.3,0.3,0.32 rough=0.6\nmesh Unit cube size=1\n");
        for (i, p) in list.iter().enumerate() {
            t += &format!(
                "obj Object.{:03} mesh=Unit mat=Grey pos={},{},{} scale={},{},{}\n",
                i + 11,
                p[0],
                p[1],
                p[2],
                p[3],
                p[4],
                p[5]
            );
        }
        scene(&t)
    };
    let guess = |list: &[[f32; 6]]| {
        find(&run(&parts(list)).1, "simple-object").map(|f| {
            assert!(f.swap, "{f:?}");
            (f.why.clone(), f.fix.join("; "))
        })
    };
    let leg = |x: f32, y: f32, h: f32| [x, y, h / 2.0, 0.04, 0.04, h];
    // back at +y: it faces the camera
    let mut chair = vec![
        [0.0, -1.0, 0.45, 0.45, 0.45, 0.05],
        [0.0, -0.8, 0.7, 0.45, 0.04, 0.5],
    ];
    chair.extend(
        [[-0.2, -1.2], [0.2, -1.2], [-0.2, -0.8], [0.2, -0.8]].map(|p| leg(p[0], p[1], 0.44)),
    );
    let (why, fix) = guess(&chair).expect("chair");
    assert!(why.starts_with("looks like a chair? on "), "{why}");
    assert!(
        fix.contains("chair_01 at=0,-1") && !fix.contains("rot="),
        "{fix}"
    );
    // the same turned: the back at -x, it looks along +x
    let turned: Vec<[f32; 6]> = chair
        .iter()
        .map(|p| [-(p[1] + 1.0), p[0] - 1.0, p[2], p[4], p[3], p[5]])
        .collect();
    let (_, fix) = guess(&turned).expect("turned chair");
    assert!(
        fix.contains(" rot=0,0,90") || fix.contains(" rot=0,0,-90"),
        "{fix}"
    );
    let sofa = [
        [0.0, -1.6, 0.22, 1.9, 0.8, 0.44],
        [0.0, -1.28, 0.6, 1.9, 0.16, 0.4],
        [-0.9, -1.6, 0.5, 0.14, 0.8, 0.25],
        [0.9, -1.6, 0.5, 0.14, 0.8, 0.25],
    ];
    assert!(guess(&sofa).expect("sofa").1.contains("sofa_0"));
    let mut table = vec![[0.0, -1.7, 0.73, 1.2, 0.7, 0.04]];
    table.extend(
        [[-0.5, -1.95], [0.5, -1.95], [-0.5, -1.45], [0.5, -1.45]].map(|p| leg(p[0], p[1], 0.72)),
    );
    assert!(guess(&table)
        .expect("table")
        .0
        .starts_with("looks like a table?"));
    // stairs, a solid block, a tower and a cross are no furniture
    let stairs: Vec<[f32; 6]> = (0..5)
        .map(|i| {
            [
                0.0,
                -1.4 + 0.2 * i as f32,
                0.1 + 0.1 * i as f32,
                1.0,
                0.2,
                0.2 + 0.2 * i as f32,
            ]
        })
        .collect();
    for (i, x) in [
        stairs,
        vec![[0.0, -1.0, 0.4, 0.9, 0.7, 0.8]],
        vec![
            [0.0, -1.0, 0.3, 0.5, 0.5, 0.6],
            [0.0, -1.0, 0.8, 0.3, 0.3, 0.4],
        ],
        vec![
            [0.0, -1.0, 0.5, 0.15, 0.15, 1.0],
            [0.0, -1.0, 0.6, 0.8, 0.15, 0.15],
        ],
    ]
    .iter()
    .enumerate()
    {
        assert!(guess(x).is_none(), "{i}: {:?}", guess(x));
    }
}

/// A lamp with a closed cone for a shade gets Kiln's lamp part in its size; a short row of books stays in its shelf.
#[test]
fn lamps_open_and_books_stay_in_the_shelf() {
    let lamp = "mat Cloth base=0.8,0.7,0.6 rough=0.9\nmat Brass base=0.6,0.4,0.2 metal=1 rough=0.3\nmesh Cone cone r1=0.22 r2=0.17 depth=0.3 verts=48\nmesh Pole cylinder r=0.012 depth=0.7 verts=24\nmesh Foot cylinder r=0.14 depth=0.02 verts=48\nobj Lamp_Shade mesh=Cone mat=Cloth pos=0,-1,0.85\nobj Lamp_Pole mesh=Pole mat=Brass pos=0,-1,0.35\nobj Lamp_Base mesh=Foot mat=Brass pos=0,-1,0.01\n";
    let (_, r) = run(&scene(lamp));
    let f = find(&r, "simple-object").unwrap_or_else(|| panic!("{}", r.text()));
    assert!(f.fix[0].starts_with("add part=floor_lamp h=1.00 shade=0.22 shade_h=0.30 at=0,-1,0 mat.shade=Cloth mat.base=Brass"), "{f:?}");
    let open = lamp.replace("Lamp_Shade", "Lamp_Head");
    assert!(find(&run(&scene(&open)).1, "simple-object").is_none());

    let side =
        |n: &str, x: f32| format!("obj {n} mesh=Unit mat=Wood pos={x},-1,0.5 scale=0.02,0.3,1\n");
    let rows = |x0: f32| {
        copies("Book", "Unit", 4, |i| {
            format!(
                "mat=Cover pos={},-1,0.66 scale=0.048,0.16,0.32",
                x0 + 0.05 * i as f32
            )
        })
    };
    let shelf = format!("mat Wood base=0.4,0.3,0.2 rough=0.6 base_tex=\"w.png\"\nmat Cover base=0.5,0.1,0.1 rough=0.6\nmesh Unit cube size=1\n{}{}obj Shelf_Board mesh=Unit mat=Wood pos=0,-1,0.49 scale=0.8,0.3,0.02\n{}", side("Shelf_L", -0.4), side("Shelf_R", 0.4), rows(0.235));
    let (_, r) = run(&scene(&shelf));
    let f = find(&r, "simple-object").unwrap_or_else(|| panic!("{}", r.text()));
    let num = |k: &str| -> Vec<f32> {
        let t = f.fix[0]
            .split(' ')
            .find_map(|w| w.strip_prefix(k))
            .expect("key");
        t.split(',').map(|x| x.parse().unwrap()).collect()
    };
    let (at, sc) = (num("at="), num("scale="));
    assert!(at[0] + 0.5 * 0.55 * sc[0] < 0.39 && sc[0] < 0.4, "{f:?}");
}

/// A photo is offered for what is big, near and natural, with words for a search; it is no finding.
#[test]
fn a_photo_is_offered_with_words_to_search_for() {
    let photo = |edit: &str| run(&scene(edit)).1.photo.map(|p| p.1);
    // the good scene: its ground is only noise
    let t = photo("").unwrap();
    assert!(t.starts_with("photo: ground (") && t.contains("is only noise") && t.contains("\"ground floor texture from above\"") && t.contains("mat ground tex=<link>"), "{t}");
    let t = photo("mat ground { base = noise(pos, 3).fac }").unwrap();
    assert!(t.contains("only noise"), "{t}");
    let t = photo("mat MossyCliff base=0.3,0.3,0.25 rough=0.9\nobj Box mesh=box mat=MossyCliff pos=0,1,2 scale=9,1,4\nobj Floor mesh=floor mat=paint").unwrap();
    assert!(t.contains("is one colour") && t.contains("\"mossy cliff box texture straight on\""), "{t}");
    for no in [
        "mat ground base=1,1,1 rough=0.8 base_tex=\"g.jpg\"",
        "mat ground { base = brick(pos*2).fac }",
        "mat ground metal=1 rough=0.2",
        "extra style \"toon\"",
        "obj Floor mesh=floor mat=paint",
        // far away
        "cam Cam lens=50 pos=0,-40,30 rot=55,0,0",
    ] {
        assert_eq!(photo(no), None, "{no}");
    }
}

/// What physics throws or drops is as fast as what keys move; what lies still is not.
#[test]
fn a_fall_by_physics_wants_motion_blur_too() {
    let fires = |e: &str| {
        let (_, r) = run(&scene(e));
        find(&r, "no-blur").map(|f| format!("{} {}", f.names[0], f.why))
    };
    let floor = "body Floor passive\n";
    let t = fires(&format!("{floor}obj Ball mesh=ball mat=paint pos=1.1,-0.3,3\nbody Ball active shape=sphere"));
    assert!(t.as_deref().is_some_and(|t| t.starts_with("Ball physics moves it about ")), "{t:?}");
    let t = fires(&format!("{floor}body Ball active shape=sphere vel=6,0,0"));
    assert!(t.is_some(), "thrown");
    assert_eq!(fires(&format!("{floor}body Ball active shape=sphere\nbody Box active shape=box")), None, "they lie on the floor");
    let t = fires("render mode=pt shutter=0.5\nobj Ball mesh=ball mat=paint pos=1.1,-0.3,3\nbody Ball active shape=sphere");
    assert_eq!(t, None);
}

/// A sharp edge that is set into its neighbours is no edge in the picture (the neck of a figure).
#[test]
fn hidden_edges_are_no_razor_edges() {
    let fires = |e: &str| {
        let (_, r) = run(&scene(e));
        find(&r, "razor-edge").map(|f| f.names.join(","))
    };
    let mats = "mat skin base=0.6,0.4,0.3 rough=0.5\nmesh neck cylinder r=0.25 depth=0.8 verts=128\nmesh head sphere r=0.5 seg=128 rings=64\nobj Box mesh=head mat=paint pos=0,0,0.3\nobj Ball mesh=head mat=paint pos=0,0,1.5\n";
    assert_eq!(fires(&format!("{mats}obj Neck mesh=neck mat=skin pos=0,0,0.95")), None);
    let t = fires(&format!("{mats}obj Neck mesh=neck mat=skin pos=-1.2,0,0.4"));
    assert_eq!(t.as_deref(), Some("Neck"), "it stands out of the head");
}

/// A turning planet of one colour is one colour; its pattern has to turn with it.
#[test]
fn what_turns_gets_its_colours_in_its_own_space() {
    let t = scene("mat PlanetRock base=0.35,0.3,0.25 rough=0.9\nobj Ball mesh=ball mat=PlanetRock pos=0,-2,1 scale=2,2,2\ntrack Sp Ball.rot linear 1:0,0,0 48:0,0,12");
    let (s, r) = run(&t);
    let f = find(&r, "flat-colour").unwrap_or_else(|| panic!("{}", r.text()));
    assert!(f.names.contains(&"PlanetRock".into()) && f.does() == Some("adds a pattern to"), "{f:?}");
    let l = f.fix.iter().find(|l| l.starts_with("mat PlanetRock {")).unwrap_or_else(|| panic!("{f:?}"));
    assert!(l.contains("noise(obj, "), "{l}");
    let s = apply(&s, &f.fix).unwrap();
    let m = s.materials.iter().find(|m| m.name == "PlanetRock").unwrap();
    assert!(m.graph.is_some() && (m.rough - 0.9).abs() < 1e-6 && (m.base[0] - 0.35).abs() < 1e-6, "{m:?}");
    assert!(find(&check(&s, "."), "flat-colour").is_none());
}

/// The crown of a tree is a natural thing.
#[test]
fn crowns_are_plants() {
    let t = format!(
        "mat leafgreen base=0.1,0.25,0.06 rough=0.9\nmesh blob sphere r=0.35 seg=64 rings=32 mat=leafgreen\n{}",
        copies("Crown", "blob", 9, |i| format!("pos={},{},{}", i as f32 * 0.9 - 3.6, 2 + i * i % 3, 1.0))
    );
    let (_, r) = run(&scene(&t));
    let said: Vec<_> = r.findings.iter().filter(|f| ["flat-colour", "same-colour", "clones"].contains(&f.rule)).map(|f| f.rule).collect();
    assert!(said.contains(&"clones") && said.contains(&"flat-colour"), "{}", r.text());
}

/// A mesh with many triangles for each pixel is named once, without a score; the same one in a large picture is not.
#[test]
fn a_mesh_finer_than_the_picture_is_slow() {
    let at = |res: &str, seg: u32| {
        let ball = format!("mesh ball sphere r=0.4 seg={seg} rings={}", seg / 2);
        let (_, r) = run(&scene(&format!("render mode=pt res={res}\n{ball}\nobj Ball mesh=ball mat=paint pos=0.5,-3,1.2 scale=2.4,2.4,2.4")));
        r
    };
    let r = at("640x360", 1200);
    let (name, line) = r.slow.clone().unwrap_or_else(|| panic!("{}", r.text()));
    assert!(name == "Ball" && line.contains(" million triangles") && r.text().contains("\n+ slow: Ball"), "{line}");
    assert_eq!(at("3840x2160", 1200).slow, None, "a third of a triangle for each pixel");
    assert_eq!(at("640x360", 64).slow, None);
}

/// A wall of grey stones with one orange stone in the photo: seen three times or more it is worth one hint. Many
/// coloured stones, an even photo, one copy, and a wall that has the words already say nothing.
#[test]
fn one_orange_stone_in_every_copy() {
    let dir = std::env::temp_dir().join(format!("kiln_same_stone_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 128 x 128, stones of 16 pixels with a joint; `orange` says which of the 64 are orange
    let photo = |name: &str, orange: fn(usize) -> bool| {
        let px: Vec<u8> = (0..128 * 128)
            .flat_map(|i| {
                let (x, y) = (i % 128, i / 128);
                let grey = 110 + (x / 16 * 7 + y / 16 * 5) as u8 % 40;
                match x % 16 == 0 || y % 16 == 0 {
                    true => [60, 57, 54, 255],
                    false if orange(y / 16 * 8 + x / 16) => [200, 95, 40, 255],
                    false => [grey, grey - 4, grey - 10, 255],
                }
            })
            .collect();
        std::fs::write(dir.join(name), jolteon_cpu::encode::encode_png_rgba(128, 128, &px)).unwrap();
    };
    photo("one.png", |k| k == 27);
    photo("many.png", |k| k % 3 == 0);
    photo("none.png", |_| false);
    let wall = |file: &str, metres: f32, words: &str| {
        let mut t = scene(&format!("mat Wall base=1,1,1 rough=0.9 base_tex=\"{file}\"\nmesh side cube size=1\nobj Wall mesh=side mat=Wall pos=0,2,1.5 scale=9,0.2,3 uv=box,{metres}"));
        if !words.is_empty() {
            t = t.replace("mat Wall ", &format!("mat Wall {words} "));
        }
        let s = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
        let r = check(&s, dir.to_str().unwrap());
        (find(&r, "same-stone").cloned(), s)
    };
    let (f, s) = wall("one.png", 1.5, "");
    let f = f.expect("the orange stone comes back");
    assert_eq!(f.names, ["Wall"]);
    assert!(f.fix[0].starts_with("mat Wall laid("), "{:?}", f.fix);
    let r = check(&apply(&s, &f.fix).unwrap(), dir.to_str().unwrap());
    assert!(find(&r, "same-stone").is_none(), "still fires after its fix");
    for (file, metres, words) in [("many.png", 1.5, ""), ("none.png", 1.5, ""), ("one.png", 9.0, ""), ("one.png", 1.5, "loose()"), ("gone.png", 1.5, "")] {
        assert_eq!(wall(file, metres, words).0, None, "{file} {metres} {words}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A mesh too big for the rays is a box to them: it is counted from its file and never built.
#[test]
fn a_huge_mesh_is_counted_and_not_built() {
    let dir = std::env::temp_dir().join(format!("kiln-huge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let built = |tris: usize| {
        let corners = [0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut bin: Vec<u8> = corners.iter().flat_map(|x| x.to_le_bytes()).collect();
        for i in 0..tris * 3 {
            bin.extend((i as u16 % 3).to_le_bytes());
        }
        let (all, idx) = (bin.len(), tris * 6);
        let mut json = format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{all}}}],"bufferViews":[{{"buffer":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":{idx}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},{{"bufferView":1,"componentType":5123,"count":{},"type":"SCALAR"}}],"meshes":[{{"name":"m","primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],"nodes":[{{"name":"Big","mesh":0}}]}}"#,
            tris * 3
        );
        while json.len() % 4 != 0 {
            json.push(' ');
        }
        let head = [
            0x4654_6C67,
            2,
            (28 + json.len() + all) as u32,
            json.len() as u32,
            0x4E4F_534A,
        ];
        let mut b: Vec<u8> = head.iter().flat_map(|x| x.to_le_bytes()).collect();
        b.extend(json.as_bytes());
        b.extend((all as u32).to_le_bytes());
        b.extend(0x004E_4942u32.to_le_bytes());
        b.extend(&bin);
        std::fs::write(dir.join("big.glb"), b).unwrap();
        let s = scene("mesh big from big.glb#Big\nobj Big mesh=big mat=paint pos=-1.5,0,0.3 rot=90,0,0");
        let s = kiln_lang::parse(&s).unwrap();
        let mut cache = MeshCache::new(&dir);
        Checker::default().check(&s, &mut cache, Opts::default());
        let big = s.meshes.iter().find(|m| m.name == "big").unwrap();
        assert_eq!(cache.count(big), Some(tris));
        cache.len()
    };
    assert_eq!(built(500_000) + 1, built(20));
    std::fs::remove_dir_all(&dir).unwrap();
}
