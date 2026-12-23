//! Compiler tests on IR-only scenes (no assets, no Blender).
use kiln_bridge::compile::{compile, delta, hier_order, plan, MatMode, Opts};
use kiln_bridge::BridgeError;
use kiln_ir::*;
use std::path::Path;

fn scene() -> Scene {
    let src = r#"kiln 1
scene t
timeline fps=24 frames=1..10
render mode=blender res=640x360
world color=0.1,0.1,0.1 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh Box cube size=1 mat=red
obj A mesh=Box pos=0,0,1
obj B parent=A pos=1,0,0
light Key area power=100 size=1,1 pos=0,-2,3
cam Cam lens=35 pos=0,-6,1 rot=90,0,0
"#;
    kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"))
}

fn opts() -> Opts {
    let d = std::env::temp_dir().join("kiln-bridge-test");
    Opts {
        native_materials: false,
        cache: d,
    }
}

#[test]
fn full_compile_builds_everything_natively() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    assert_eq!(p.files.len(), 0);
    assert_eq!(
        p.mats.values().copied().collect::<Vec<_>>(),
        vec![MatMode::Native]
    );
    let c = compile(&s, &p).unwrap();
    let sc = &c.script;
    assert!(sc.starts_with("begin(\"t\",24.0,1,10)\n"));
    for call in [
        "mat_graph(\"red\"",
        "mesh_bin(\"Box\"",
        "mesh_obj(\"A\",\"Box\"",
        "empty(\"B\",\"A\"",
        "light(\"Key\",\"AREA\"",
        "cam(\"Cam\"",
        "world(",
        "render(",
        "end(\"Cam\")",
    ] {
        assert!(sc.contains(call), "missing {call} in\n{sc}");
    }
    assert_eq!(c.stats.native_objects, 4);
    // deterministic
    assert_eq!(compile(&s, &p).unwrap().script, c.script);
}

#[test]
fn hierarchy_parents_first() {
    let s = scene();
    let names: Vec<String> = hier_order(&s)
        .iter()
        .map(|i| s.object(*i).unwrap().name.clone())
        .collect();
    let a = names.iter().position(|n| n == "A").unwrap();
    let b = names.iter().position(|n| n == "B").unwrap();
    assert!(a < b);
}

#[test]
fn deltas_patch_without_rebuild() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    // transform
    let mut s1 = s.clone();
    let a = s1.index().find(Kind::Object, "A").unwrap();
    s1.object_mut(a).unwrap().xf.pos[0] = 2.0;
    let c = delta(&s, &s1, &diff(&s, &s1), &p).unwrap();
    assert!(
        c.script.starts_with("xf(\"A\",[[2.0,0.0,1.0]"),
        "{}",
        c.script
    );
    // material
    let mut s2 = s1.clone();
    s2.materials[0].rough = 0.9;
    let c = delta(&s1, &s2, &diff(&s1, &s2), &p).unwrap();
    assert!(c.script.starts_with("mat_graph(\"red\""), "{}", c.script);
    // light + camera + world + visibility
    let mut s3 = s2.clone();
    let k = s3.index().find(Kind::Object, "Key").unwrap();
    if let ObjKind::Light(l) = &mut s3.object_mut(k).unwrap().kind {
        l.power = 50.0;
    }
    s3.object_mut(a).unwrap().visible = false;
    s3.world.strength = 2.0;
    let c = delta(&s2, &s3, &diff(&s2, &s3), &p).unwrap();
    for call in ["light_set(\"Key\"", "vis(\"A\",False)", "world("] {
        assert!(c.script.contains(call), "missing {call} in {}", c.script);
    }
}

/// EEVEE traces while the scene has glass, in a live session too: an edit that adds or removes it sends the switch.
#[test]
fn glass_that_comes_or_goes_switches_raytracing() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    let mut glass = s.clone();
    glass.materials[0].transmission = 1.0;
    let script = |a: &Scene, b: &Scene| delta(a, b, &diff(a, b), &p).unwrap().script;
    let (on, off) = (script(&s, &glass), script(&glass, &s));
    assert!(on.contains("render(") && on.contains("\"use_raytracing\":True"), "{on}");
    assert!(off.contains("render(") && off.contains("\"use_raytracing\":False"), "{off}");
    let mut rough = glass.clone();
    rough.materials[0].rough = 0.7;
    assert!(!script(&glass, &rough).contains("render("), "nothing to switch");
    // the scene's own word wins
    for says in [true, false] {
        let mut t = glass.clone();
        t.render.extras.insert("eevee".into(), serde_json::json!({"use_raytracing": says}));
        let c = compile(&t, &plan(&t, Path::new("."), &opts()).unwrap()).unwrap().script;
        assert!(c.contains(if says { "\"use_raytracing\":True" } else { "\"use_raytracing\":False" }), "{says}");
    }
}

/// `time` in a material graph is a driver that holds the frame rate: a new rate sends the material again, after the timeline.
#[test]
fn a_new_frame_rate_reaches_materials_that_read_time() {
    let s = kiln_lang::parse(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..47\nmat a { rough = fract(time) }\nmat b { rough = obj.x }\nmesh c cube size=1 mat=a\nobj A mesh=c\nobj B mesh=c mat=b\n",
    )
    .unwrap();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    let mut t = s.clone();
    t.timeline.fps = 30.0;
    let c = delta(&s, &t, &diff(&s, &t), &p).unwrap().script;
    let at = |x: &str| c.find(x);
    assert!(at("timeline(30").is_some() && at("timeline(30") < at("mat_graph(\"a\""), "{c}");
    assert!(at("mat_graph(\"b\"").is_none(), "{c}");
}

#[test]
fn mesh_change_needs_reload() {
    let s = scene();
    let p = plan(&s, Path::new("."), &opts()).unwrap();
    let mut s1 = s.clone();
    s1.meshes[0].src = MeshSrc::Prim(Prim::Sphere {
        r: 1.0,
        seg: 16,
        rings: 8,
    });
    match delta(&s, &s1, &diff(&s, &s1), &p) {
        Err(BridgeError::NeedsReload { why }) => assert!(why.contains("mesh"), "{why}"),
        other => panic!("expected NeedsReload, got {:?}", other.map(|c| c.script)),
    }
}

#[test]
fn missing_asset_is_a_compile_error() {
    let mut s = scene();
    s.meshes[0].src = MeshSrc::Ref(AssetRef::parse("nope.glb#Box"));
    match plan(&s, Path::new("/nonexistent"), &opts()) {
        Err(BridgeError::Compile { msg }) => assert!(msg.contains("nope.glb")),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("expected an error"),
    }
}

/// A transmissive material raises the Cycles light-path limits sent to Blender (its default 4
/// glossy bounces render thick glass black); `render bounces=` overrides both.
#[test]
fn glass_raises_cycles_bounces() {
    let b = |src: &str| {
        let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
        let c = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap()).unwrap();
        let i = c
            .script
            .find("\"glossy_bounces\":")
            .expect("no glossy_bounces");
        c.script[i + 17..]
            .split([',', '}'])
            .next()
            .unwrap()
            .to_string()
    };
    let src = kiln_lang::print(&scene());
    assert_eq!(b(&src), "4");
    let glass = src.replace("rough=0.4", "rough=0.4 transmission=1");
    assert_eq!(b(&glass), "16");
    let set = glass.replace("res=640x360", "res=640x360 bounces=8");
    assert_eq!(b(&set), "8");
    let set = glass.replace("res=640x360", "res=640x360 bounces=8,2,6,8,8");
    assert_eq!(b(&set), "6");
    // render x= bpy paths reach Blender, after render() so they win
    let x = src.replace(
        "res=640x360",
        r#"res=640x360 x={"bpy":{"cycles":{"glossy_bounces":32}}}"#,
    );
    let s = kiln_lang::parse(&x).unwrap();
    let sc = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap())
        .unwrap()
        .script;
    let i = sc
        .find(r#"extras("","cycles",{"glossy_bounces":32})"#)
        .unwrap_or_else(|| panic!("{sc}"));
    assert!(sc.find("render(").unwrap() < i);
    // adaptive sampling stops at noise 0.1 unless x= cycles says otherwise
    let sc = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap())
        .unwrap()
        .script;
    assert!(sc.contains(r#""adaptive_threshold":0.1"#), "{sc}");
    let x = src.replace(
        "res=640x360",
        r#"res=640x360 x={"cycles":{"adaptive_threshold":0.01}}"#,
    );
    let s = kiln_lang::parse(&x).unwrap();
    let sc = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap())
        .unwrap()
        .script;
    assert!(
        sc.contains(r#""adaptive_threshold":0.01"#) && !sc.contains(r#""adaptive_threshold":0.1"#),
        "{sc}"
    );
}

/// A scene with fur and smoke, edited while Blender has it loaded.
mod live {
    use super::*;

    const FUR: &str = "kiln 1\nscene f\ntimeline fps=24 frames=1..10\nmat fur base=0.4,0.25,0.12\nmat skin base=0.8,0.5,0.4\n\
        mat Puff volume=3\nmesh b sphere seg=12 mat=skin\nmesh p sphere seg=8 mat=Puff\nobj Up\nobj Body parent=Up mesh=b\nobj P mesh=p\n\
        strands Body count=50 length=0.1 mat=fur\n";

    fn edit(from: &str, to: &str) -> Result<String, String> {
        let s = kiln_lang::parse(from).unwrap_or_else(|e| panic!("{e:?}"));
        let mut n = kiln_lang::parse(to).unwrap_or_else(|e| panic!("{e:?}"));
        n.adopt_ids(&s);
        let p = plan(&s, Path::new("."), &opts()).unwrap();
        match delta(&s, &n, &diff(&s, &n), &p) {
            Ok(c) => Ok(format!("{}{}", c.script, c.notes.join("\n"))),
            Err(BridgeError::NeedsReload { why }) => Err(why),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn strands_grow_again_on_a_reload() {
        let e = |a: &str, b: &str| edit(FUR, &FUR.replace(a, b));
        let changed = Err("the strands of Body changed".to_string());
        assert_eq!(e("length=0.1", "length=0.2"), changed);
        assert_eq!(e("strands Body count=50 length=0.1 mat=fur\n", ""), changed);
        assert_eq!(edit(&FUR.replace("strands Body count=50 length=0.1 mat=fur\n", ""), FUR), changed);
        let bigger = Err("the strands of Body grow again at its new size".to_string());
        assert_eq!(e("obj Body parent=Up", "obj Body parent=Up scale=2"), bigger);
        assert_eq!(e("obj Up", "obj Up scale=2"), bigger);
        // hair has its own copy of the material, by `mat=` or from the body
        let copy = Err("the strands of Body have a copy of the material".to_string());
        assert_eq!(e("mat fur base=0.4", "mat fur base=0.1"), copy);
        let own = FUR.replace(" mat=fur\n", "\n");
        assert_eq!(edit(&own, &own.replace("mat skin base=0.8", "mat skin base=0.1")), copy);
        // everything else stays quick
        assert!(e("obj Body parent=Up", "obj Body parent=Up pos=1,0,0 rot=0,0,20").unwrap().starts_with("xf(\"Body\""));
        assert!(e("mat skin base=0.8", "mat skin base=0.1").unwrap().starts_with("mat_graph(\"skin\""));
        assert!(e("obj Body parent=Up", "obj Body parent=Up hide=true").unwrap().starts_with("vis(\"Body\",False)"));
        assert!(e("obj Body parent=Up", "obj Body parent=Up camera=false shadow=off").unwrap().starts_with("rays(\"Body\",False,False)"));
        // all four switches are said at once: Blender's side takes what is missing for off
        let c = "obj Body parent=Up shadow_catcher=true";
        assert!(e("obj Body parent=Up", c).unwrap().starts_with("rays(\"Body\",True,True,True,False)"));
        let on = FUR.replace("obj Body parent=Up", c);
        assert!(edit(&on, &on.replace(c, &format!("{c} shadow=off"))).unwrap().starts_with("rays(\"Body\",False,True,True,False)"));
        assert!(edit(&on, FUR).unwrap().starts_with("rays(\"Body\",True,True)"));
    }

    #[test]
    fn smoke_stays_smoke() {
        let t = edit(FUR, &FUR.replace("volume=3", "volume=5")).unwrap();
        assert!(t.starts_with("mat_volume(\"Puff\"") && t.contains("5.0") && !t.contains("mat_graph("), "{t}");
        let t = edit(FUR, &FUR.replace("mat Puff volume=3\n", "mat Puff volume=3\nmat New volume=1\n")).unwrap();
        assert!(t.starts_with("mat_volume(\"New\"") && !t.contains("mat_graph("), "{t}");
        let t = edit(FUR, &FUR.replace("mat Puff volume=3", "mat Puff rough=0.3")).unwrap();
        assert!(t.starts_with("mat_graph(\"Puff\""), "{t}");
    }

    #[test]
    fn fog_edits_reach_blender() {
        let w = |l: &str| FUR.replace("mat fur", &format!("{l}\nmat fur"));
        let boxed = w("world fog=0.3 fog_min=-3,-3,0 fog_max=3,3,3");
        let t = edit(&boxed, FUR).unwrap();
        assert!(t.starts_with("world(") && !t.contains("no end"), "{t}");
        let t = edit(&boxed, &w("world fog=0.3")).unwrap();
        assert!(t.contains("Blender's fog has no end and swallows sun and sky"), "{t}");
        let over = w("world fog=0.3 fog_height=1 fog_over=Body");
        assert!(edit(&w("world fog=0.3 fog_height=1"), &over).unwrap().contains("Blender counts fog_base= and fog_height= from z = 0"));
        // wind is written per frame
        let blown = w("world fog=0.3 fog_height=1 fog_noise=0.5 fog_wind=1,0,0");
        assert_eq!(edit(&blown, &blown.replace("fps=24", "fps=60")), Err("fps changed under a wind".into()));
        assert!(edit(FUR, &FUR.replace("fps=24", "fps=60")).unwrap().starts_with("timeline(60.0"));
    }

    #[test]
    fn every_part_of_the_body_colours_its_own_fur() {
        let part = |x: f32| PrimData {
            mode: 4,
            positions: vec![[x, 0., 0.], [x + 1., 0., 0.], [x, 1., 0.]],
            ..PrimData::default()
        };
        let mut s = kiln_lang::parse(&FUR.replace(" mat=fur\n", "\n")).unwrap();
        s.meshes[0].src = MeshSrc::Inline(Box::new(MeshData { prims: vec![part(0.), part(2.)] }));
        s.meshes[0].mats = vec![s.materials[0].id, s.materials[1].id];
        let script = |s: &Scene| compile(s, &plan(s, Path::new("."), &opts()).unwrap());
        let t = script(&s).unwrap().script;
        assert!(t.contains("strands(\"Body.strands0\",\"Body\"") && t.contains("strands(\"Body.strands0.1\",\"Body\""), "{t}");
        assert!(t.contains("\"mat\":\"fur\"") && t.contains("\"mat\":\"skin\""), "{t}");
        // one material for both parts: one object
        s.meshes[0].mats[1] = s.meshes[0].mats[0];
        assert!(!script(&s).unwrap().script.contains("strands0.1"));
        // a mask that cannot be read stops, as in fast and pt
        s.objects.iter_mut().find(|o| o.name == "Body").unwrap().strands[0].map = Some(AssetRef::parse("missing.png"));
        let e = script(&s).err().unwrap().to_string();
        assert!(e.contains("strands on Body: map") && e.contains("missing.png"), "{e}");
    }

    #[test]
    fn soft_smoke_fades_along_its_own_shape() {
        let src = "kiln 1\nscene f\nmat Puff volume=3 volume_soft=0.6\nmesh p sphere mat=Puff\nmesh q cube mat=Puff\nmesh c cylinder mat=Puff\n\
            mesh r sphere seg=12 mat=Puff\nobj P mesh=p\nobj Q mesh=q\nobj C mesh=c\nobj R mesh=r\n";
        // a sphere from a file is a sphere too
        let mut s = kiln_lang::parse(src).unwrap();
        let MeshSrc::Prim(p) = &s.meshes[3].src else { panic!() };
        s.meshes[3].src = MeshSrc::Inline(Box::new(kiln_io::prim::build(p)));
        let t = compile(&s, &plan(&s, Path::new("."), &opts()).unwrap()).unwrap().script;
        let line = |start: &str| t.lines().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start} in\n{t}")).to_string();
        for (name, shape) in [("Puff", "BALL"), ("Puff~BOX", "BOX"), ("Puff~CYLINDER", "CYLINDER")] {
            assert!(line(&format!("mat_volume(\"{name}\"")).contains(&format!("\"shape\":\"{shape}\"")), "{t}");
        }
        for (mesh, mat) in [("p", "\"Puff\""), ("q", "Puff~BOX"), ("c", "Puff~CYLINDER"), ("r", "\"Puff\"")] {
            assert!(t.lines().any(|l| l.contains(&format!("(\"{mesh}\"")) && l.contains(mat)), "{mesh}: {t}");
        }
        // an edit reaches all of them
        let t = edit(src, &src.replace("volume=3", "volume=5")).unwrap();
        assert_eq!(t.matches("mat_volume(").count(), 3, "{t}");
    }
}

/// What a live session gets for an edit of a lamp or a camera is what a load would give: keys that depend on it go along.
#[test]
fn keys_follow_an_edit_of_their_lamp_or_camera() {
    let head = "kiln 1\nscene t\ntimeline fps=24 frames=1..24\nobj Post pos=0,3,0\nobj Kid parent=Post\n";
    let keys = "clip c\ntrack c Lamp.color linear 1:1,1,1 24:1,1,1\ntrack c Cam.focus linear 1:2 24:8\n";
    let of = |l: &str| kiln_lang::parse(&format!("{head}{l}\n{keys}")).unwrap_or_else(|e| panic!("{e:?}"));
    let tracks = |c: &str| c.lines().filter(|l| l.starts_with("track(")).map(str::to_string).collect::<Vec<_>>();
    let (warm, still) = ("light Lamp point power=10 temp=2700", "cam Cam pos=0,-5,0");
    for (a, b, n) in [
        (format!("{warm}\n{still}"), format!("light Lamp point power=10 temp=9000\n{still}"), 1),
        (format!("{warm}\n{still}"), format!("{warm}\n{still} fstop=1.8"), 1),
        (format!("{warm}\n{still} fstop=2 focus_obj=Post"), format!("{warm}\n{still} fstop=2 focus=3"), 1),
        (format!("{warm}\n{still}"), format!("light Lamp point power=20 temp=2700\n{still}"), 0),
    ] {
        let (a, b) = (of(&a), of(&b));
        let p = plan(&a, Path::new("."), &opts()).unwrap();
        let c = delta(&a, &b, &diff(&a, &b), &p).unwrap();
        let sent = tracks(&c.script);
        assert_eq!(sent.len(), n, "{}", c.script);
        let full = tracks(&compile(&b, &plan(&b, Path::new("."), &opts()).unwrap()).unwrap().script);
        assert!(sent.iter().all(|l| full.contains(l)), "{sent:?}\n{full:?}");
    }
    // switched off again: the keys have to go
    let (a, b) = (of(&format!("{warm}\n{still} fstop=2")), of(&format!("{warm}\n{still}")));
    let p = plan(&a, Path::new("."), &opts()).unwrap();
    assert!(matches!(delta(&a, &b, &diff(&a, &b), &p), Err(BridgeError::NeedsReload { .. })));
}

/// `render round=` is not drawn by Blender: a line says so, and nothing is said without it.
#[test]
fn rounded_edges_are_named_as_left_out() {
    let notes = |r: &str| {
        let s = kiln_lang::parse(&format!("kiln 1\nscene s\nrender res=64x64{r}\nmesh c cube\nobj C mesh=c\n")).unwrap();
        let p = plan(&s, Path::new("."), &opts()).unwrap();
        compile(&s, &p).unwrap().notes
    };
    assert!(notes("").is_empty());
    let n = notes(" round=auto");
    assert!(n.len() == 1 && n[0].contains("round=") && n[0].contains("sharp"), "{n:?}");
}
