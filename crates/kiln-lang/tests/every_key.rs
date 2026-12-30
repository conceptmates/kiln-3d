//! Every key of every kind of statement, walked over the parser's own table: a value that changes is a change to
//! [`kiln_ir::diff`] (or the edit is thought to do nothing and is not written), and the writer of scene files can put it
//! into a file without touching anything else. A new kind of statement or key fails here until both know it.
use kiln_lang::edit::{key_schema, patch_line, tokens};
use kiln_lang::filetext::{patch, printed};
use kiln_lang::keys::{shape, SHAPES};
use std::collections::BTreeSet;

/// One of everything, some kinds in several forms.
const FILE: &str = r##"kiln 1
# top
scene all
timeline fps=24 frames=0..47   # two seconds
render   res=320x180
world color=0.1,0.1,0.1 fog=0.1 fog_min=-1,-1,0 fog_max=1,1,2 fog_height=2	# grey
bloom strength=0.5 # soft
extra note "hello"
ramp Bands constant 0:0.2,0.2,0.2 0.5:1,1,1
mat Red base=#ff6600 # brand
mat Blue base=#0000ff
mat Toon toon=Bands
mat Tex base_tex=a.png mr_tex=a.png normal_tex=a.png ao_tex=a.png emit_tex=a.png transmission_tex=a.png clearcoat_tex=a.png clearcoat_rough_tex=a.png clearcoat_normal_tex=a.png specular_tex=a.png specular_color_tex=a.png aniso_tex=a.png height_tex=a.png translucency_tex=a.png translucency_color_tex=a.png
shader wood(scale=1, dark=#2b1a10) { n = noise(obj, scale=4*scale); base = ramp(n, dark, #8a6a4a) }
shader Spare(k=1) { base = noise(obj, scale=k) }
mat Haze volume=3 volume_noise=0.3 volume_color=0.5,0.6,0.7
mat Silk sheen=0.5 film=400
mat Planks wood(scale=2) rough=0.4 # of the shed
mat Bark {
  // the grain (along z
  base = noise(obj, scale=4) // "quoted
} metal=0.1 # tree
tex Star star points=5 fill=#ffd23c fill2=#ff7a1a
tex Check rect w=0.5 h=0.5
tex Ring ring
tex Poly poly
tex Disc disc
mesh Box cube size=1
mesh Ball sphere r=0.5
mesh Ico ico r=0.5
mesh Plane plane size=4
mesh Cyl cylinder r=0.5 depth=1
mesh Cone cone r1=0.5 depth=1
mesh Ring torus
mesh Poly poly
mesh Card rrect w=1 h=1
mesh Star2 star
obj Floor mesh=Plane mat=Blue
obj A mesh=Box pos=0,0,1 mat=Red # a
obj B mesh=Ball pos=1,0,1 parent=A
obj C mesh=Box pos=2,0,3
obj Loose mesh=Box pos=4,0,3
obj D mesh=Box outline=0.01 ink=Blue pos=3,0,1
obj Rock mesh=Box disp=a.png height=0.1
obj Soft mesh=Box subsurf=2
obj Hand mesh=Box parent=Rig bone=upper
obj Rig pos=5,0,0
paint Splat splat on=A at=0,-1,1 r=0.2 # blot
paint Mud dirt on=B
paint Sign stamp on=A at=0,-1,1 tex=a.png size=0.4 turn=5
strands A count=20 length=0.1 # coat
strands A count=9 length=0.2 near=0,0,1,0.3
strands A count=9 near=0,0,2,0.3
light Key area power=300 pos=0,0,4
light Sun sun strength=3
light Spot spot power=30
light Dot point power=30
cam Cam lens=50 pos=0,-4,1
cam Cam2 lens=35 pos=0,-9,1
cam Shot shot=medium of=A over=B side=left angle=10
cam Pano pano=equirect
cam Round pano=cylinder
cam Lens pano=poly
cam Two stereo=offaxis
skin Skin joints=A,B
clip Main
track Main A.pos linear 0:0,0,1 47:1,0,1 # up
shot one frames=1..20 cam=Cam
shot two frames=21..40 cam=Cam2
shot three frames=41..47 cam=Cam scene=other.kiln src=10
lineart Lines source=scene edges=contour,crease
tune Dive frames=1..20 spp=24 # by hand
tune Rest frames=21..47
geo Trees scatter on=Floor inst=B density=1 seed=3
geo Row array inst=B count=4 step=1,0,0
geo Tiles grid inst=B nx=2 ny=2 size=2,2
comp glow glare type=bloom strength=0.3
comp grade color_balance
comp soft blur
bone Rig.upper head=0,0,0 tail=0,0,1
bone Rig.lower head=0,0,1 tail=0,0,2 parent=upper connect
bone Rig.goal head=0,0,2 tail=0,0,2.5
pose Rig.upper rot=0,0,20
ik Rig.lower target=A chain=2
con Rig.upper track_to target=A
con Cam2 track_to target=A
physics gravity=0,0,-9.81 frames=0..40
code Set n=2 {
  # inner
  box(size=[n, 1, 1], pos=[0, 0, 9])
}   # end
particles Rain pos=0,0,5 from=box area=2,2,0.2 rate=10 life=1 vel=0,0,-5 size=0.01 # drops
particles F pos=0,0,3 rate=5 code=snow.main args={"n":1}
particles E from=hit:Rain count=2..3 life=0.2 vel=0,0,1 size=0.01
smoke Fire pos=0,0,4 fire=1 around=A # camp
smoke Cloud pos=3,0,4 file=c.vdb soot=0.5
liquid Milk pos=0,0,6 what=milk pour=0.3 around=A # poured
water Sea wind=6 color=ocean # open
water Pond
wave Sea height=4 # big
float Rock on=Sea size=3 # adrift
force Rain turbulence strength=3
force Rain vortex strength=3
force E flock
force E path along=0,0,0,1,0,2
force Rain attract to=A strength=3
move Cam orbit of=A by=60 frames=0..47
move Cam handheld amount=0.6
move Cam2 dolly by=1 frames=0..10
rule Rain size = 0.01*(1-age)
body Floor passive
body A active mass=2
body C active
body Loose active
body D soft
cloth B silk pin=top
joint A hinge to=Floor at=0,0,1 axis=0,0,1
joint C spring to=A
# last
"##;

/// Keys that are not printed on their line, each with the reason.
const SILENT: &[(&str, &str)] = &[
    // the number of the edit: not part of the scene
    ("scene", "rev"),
    // printed on the line of its object, which is walked
    ("particles", "pos"),
    ("particles", "rot"),
    ("particles", "parent"),
    ("smoke", "pos"),
    ("liquid", "pos"),
];

/// Keys that say nothing without another one on the line: the start of their names, and the other one.
const WITH: &[(&str, &str, &str)] = &[
    ("liquid", "fill", "in=A"),
    ("world", "sky_", "sky=true"),
    ("world", "clouds_", "sky=true clouds=few"),
    ("world", "clouds", "sky=true"),
    ("world", "pano_at", "pano=a.jpg ground=1.6"),
    ("world", "lens", "photo=a.jpg"),
    ("world", "horizon", "photo=a.jpg"),
    ("world", "roll", "photo=a.jpg"),
    ("world", "depth_ends", "photo=a.jpg depth=a.png"),
    ("world", "depth", "photo=a.jpg"),
    ("world", "ground", "pano=a.jpg"),
    ("world", "dome", "pano=a.jpg"),
];

fn values(ty: &str) -> Vec<String> {
    let v: &[&str] = match ty {
        "num" | "int" | "angle" => &["0.37", "3", "7", "1", "0", "33", "128", "2500"],
        "bool" => &["true", "false"],
        "vec2" => &["0.2,0.3", "2,3"],
        "vec3" | "angle3" => &["0.2,0.3,0.4", "10,20,30"],
        "col" => &["#123456"],
        "irange" => &["3..9", "0..60"],
        "nrange" => &["0.1..0.2", "3"],
        "res" => &["64x32"],
        "json" => &["{\"a\":1}"],
        "nums" => &["0.1,0.2,0.3", "0.1,0.2,0.3,1", "1,2"],
        "vec5" => &["0.1,0.2,30,2,3"],
        _ => &[],
    };
    if let Some(o) = ty.strip_prefix("enum(") {
        return o
            .trim_end_matches(')')
            .split('|')
            .map(String::from)
            .collect();
    }
    let more = [
        "A",
        "B",
        "Floor",
        "Red",
        "Blue",
        "Cam2",
        "Box",
        "Bands",
        "Star",
        "Skin",
        "Rig",
        "Rig.goal",
        "goal",
        "lower",
        "Main",
        "Pond",
        "aces",
        "Lines",
        "A,B",
        "Red,Blue",
        "a.png",
        "a.wav",
        "\"some text\"",
        "A.pos",
        "0.5",
        "3",
        "0.2,0.3",
        "0.2,0.3,0.4",
        "10..20",
        "0:1,1:0",
        "0:0,1:1",
        "\"0:0 1:1\"",
        "true",
        "false",
        "85",
        "x",
        "-y",
        "all",
        "top",
        "box",
        "sphere",
        "hit:Rain",
        "ball",
        "A.vert",
        "linear",
        "smooth",
        "cotton",
        "die",
        "streak",
        "#ff0000",
        "rand",
        "4x4@12",
        "0,0,0,1,0,3",
        "contour",
        "full",
        "bottom",
        "1,2,3,4,5",
        "\"dir = vec3(x, y, -1)\"",
        "Filmic",
    ];
    v.iter().copied().chain(more).map(String::from).collect()
}

fn whole() -> String {
    let es = kiln_lang::seq::parse_doc(FILE).err().unwrap_or_default();
    let es: Vec<String> = es.iter().map(|e| e.to_string()).collect();
    assert!(es.is_empty(), "{}", es.join("\n"));
    printed(FILE, "all").unwrap()
}

fn sorted(t: &str) -> Vec<String> {
    let mut v = statements(t);
    v.sort();
    v
}

fn statements(p: &str) -> Vec<String> {
    kiln_lang::code::fold(p).lines().map(String::from).collect()
}

#[test]
fn a_changed_key_is_a_change_and_can_be_written() {
    // side by side: `mat` alone has a hundred keys
    let each: Vec<_> = (0..6)
        .map(|n| std::thread::spawn(move || walk(n, 6)))
        .collect();
    let seen: usize = each.into_iter().map(|t| t.join().unwrap()).sum();
    assert!(seen >= 370, "{seen} keys");
}

/// Every `every`th key from the `n`th: how many it changed.
fn walk(n: usize, every: usize) -> usize {
    let old = whole();
    let base = kiln_lang::parse(&old).unwrap();
    let lines = statements(&old);
    let (mut seen, mut deaf, mut mute) = (0, vec![], vec![]);
    let mut no = 0;
    for (kw, _) in SHAPES {
        let Some(sc) = key_schema(kw) else { continue };
        let of: Vec<usize> = (0..lines.len())
            .filter(|i| tokens(&lines[*i]).first().is_some_and(|t| t.text == *kw))
            .collect();
        assert!(!of.is_empty(), "no line of `{kw}` in FILE");
        for (key, ty) in &sc.keys {
            no += 1;
            if no % every != n {
                continue;
            }
            let tries = of
                .iter()
                .flat_map(|i| values(ty).into_iter().map(move |v| (*i, v)));
            let mut hit = false;
            for (i, v) in tries {
                let word = tokens(&lines[i])
                    .get(1)
                    .map_or(String::new(), |t| t.text.clone());
                let name = !matches!(
                    *kw,
                    "timeline" | "render" | "world" | "bloom" | "physics" | "extra"
                );
                let edit = match name {
                    true => format!("{kw} {word} {key}={v}"),
                    false => format!("{kw} {key}={v}"),
                };
                let with = WITH.iter().find(|w| w.0 == *kw && key.starts_with(w.1));
                let edit = with.map_or(edit.clone(), |w| format!("{edit} {}", w.2));
                let Ok(l) = patch_line(&lines[i], &edit) else {
                    continue;
                };
                let mut all = lines.clone();
                all[i] = l.clone();
                let src = kiln_lang::code::unfold(&all.join("\n"));
                let Some(new) = printed(&src, "all").filter(|n| {
                    *n != old && (with.is_none() || n.contains(&format!(" {key}=")))
                }) else {
                    continue;
                };
                hit = true;
                let mut s = kiln_lang::parse(&new).unwrap();
                s.adopt_ids(&base);
                if kiln_ir::diff(&base, &s).is_empty() {
                    mute.push(l.clone());
                }
                match patch(FILE, "all", &old, &new) {
                    Ok(t) => {
                        let n =
                            |t: &str| t.lines().filter(|l| FILE.lines().any(|x| x == *l)).count();
                        assert!(n(&t) + 2 >= n(FILE), "{l}\n{t}");
                    }
                    Err(e) => mute.push(format!("{l}: {e}")),
                }
                break;
            }
            seen += hit as usize;
            if !hit && !SILENT.contains(&(*kw, key.as_str())) {
                deaf.push(format!("{kw} {key}: {ty}"));
            }
        }
    }
    assert!(
        mute.is_empty(),
        "changed, but not seen or not written:\n{}",
        mute.join("\n")
    );
    assert!(
        deaf.is_empty(),
        "no value found that changes:\n{}",
        deaf.join("\n")
    );
    seen
}

/// Each statement of the file taken out, one after the other.
#[test]
fn a_line_less_is_a_change_and_can_be_written() {
    let old = whole();
    let base = kiln_lang::parse(&old).unwrap();
    let lines = statements(&old);
    let mut kinds = BTreeSet::new();
    for i in 0..lines.len() {
        let mut less = lines.clone();
        less.remove(i);
        let src = kiln_lang::code::unfold(&less.join("\n"));
        let Some(new) = printed(&src, "all").filter(|n| *n != old) else {
            continue;
        };
        let mut s = kiln_lang::parse(&new).unwrap();
        s.adopt_ids(&base);
        // the object is made by its other lines
        if sorted(&new) == sorted(&old) {
            continue;
        }
        assert!(!kiln_ir::diff(&base, &s).is_empty(), "{}", lines[i]);
        let t = patch(FILE, "all", &old, &new).unwrap_or_else(|e| panic!("{}: {e}", lines[i]));
        // back again: with the remark it had, as `undo` does it
        let back = patch(&t, "all", &new, &old).unwrap_or_else(|e| panic!("{}: {e}", lines[i]));
        let back = printed(&back, "all").unwrap();
        assert_eq!(sorted(&back), sorted(&old), "{}", lines[i]);
        kinds.insert(tokens(&lines[i])[0].text.clone());
    }
    println!("{kinds:?}");
    for (kw, _) in SHAPES
        .iter()
        .filter(|s| shape(s.0).is_some() && key_schema(s.0).is_some())
    {
        // others hang on these, or the file has them anyway
        let needed = matches!(
            *kw,
            "scene" | "timeline" | "render" | "world" | "mesh" | "ramp" | "clip"
        );
        assert!(needed || kinds.contains(*kw), "`{kw}` was never taken out");
    }
}
