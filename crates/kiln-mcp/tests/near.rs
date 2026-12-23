//! A name that does not exist is answered with the nearest that do, a nonsense key with the keys there are.
use kiln_mcp::{Config, Server};
use serde_json::json;

const SCENE: &str = "kiln 1\nscene near\nmat Oak base=0.5,0.3,0.1\nmat OakDark base=0.2,0.1,0.05\nmat Steel base=0.6,0.6,0.6 metal=1\nmat Glass transmission=1\n\
mesh Leg cube size=0.1\nmesh Top cube size=1\nobj Table\nobj TableLeg1 mesh=Leg parent=Table\nobj TableLeg2 mesh=Leg parent=Table\nobj TableTop mesh=Top parent=Table\nobj Lamp mesh=Leg\nlight Key area power=100\ncam Cam pos=0,-5,1 rot=80,0,0\n";

fn open(name: &str) -> Server {
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("near-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("s.kiln"), SCENE).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    let (t, e) = s.call("scene", &json!({"open": "s.kiln"}));
    assert!(!e, "{t}");
    s
}

fn refused(s: &mut Server, l: &str) -> String {
    let (t, e) = s.call("edit", &json!({ "kiln": l }));
    println!("> {l}\n{t}\n");
    assert!(e, "{l}: {t}");
    t
}

#[test]
fn a_wrong_name_gets_the_three_nearest_that_exist() {
    let mut s = open("names");
    for (l, first) in [
        ("obj New mesh=Topp", "Top"),
        ("obj TableTop mat=Oack", "send: obj TableTop mat=Oak; also near: OakDark, Glass (4 in all"),
        ("rm Tabletop", "TableTop"),
        ("body Tableleg active", "TableLeg1"),
        ("add part=coffe_table", "nearest: table, "),
        ("add part=ottoman", "nearest: "),
        ("add part=cube mat=oak_dark name=Box", "OakDark"),
        ("add preset=snowfall", "snow"),
        ("cam Cam focus_obj=Lampe", "Lamp"),
        ("light Key aim=Lmap", "Lamp"),
        ("key Lamo frame=3 pos=0,0,1", "Lamp"),
    ] {
        let t = refused(&mut s, l);
        let hint = t.split("; hint: ").nth(1).unwrap_or_else(|| panic!("no hint: {t}"));
        assert!(hint.contains(first), "{l}: {t}");
    }
}

#[test]
fn a_file_that_is_not_there() {
    let mut s = open("files");
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("near-files");
    for f in ["wood.png", "wood_dark.png", "chair.glb", "sky.hdr"] {
        std::fs::write(d.join(f), "x").unwrap();
    }
    for l in ["mat Oak base_tex=\"wod.png\"", "import \"chiar.glb\" at=0,0,0", "world hdri=\"sky.exr\"", "mesh M from \"chir.glb#A\"", "obj TableTop disp=\"wodo.png\" height=0.1",
              "strip A image=\"wod.png\" frames=1..9", "sound S file=\"song.wav\" frames=1..9"] {
        let (t, e) = s.call("edit", &json!({ "kiln": l }));
        println!("> {l} {e}\n{t}\n");
        assert!(t.contains("no file ") && !t.contains("near-files"), "{l}: {t}");
        let near = if l.starts_with("sound") { "none of its kind" } else { "nearest: " };
        assert!(t.contains(near), "{l}: {t}");
    }
    // in a list it is one mistake, and what stands on it is no other
    let (t, e) = s.call("edit", &json!({"kiln": "mesh M from \"chir.glb#A\"\nobj A mesh=M\nobj B mesh=Top"}));
    assert!(e && t.starts_with("not in yet: 2 of 3 lines are good, held") && t.contains("hang on 1, not looked at: 2"), "{t}");
    let t = s.call("edit", &json!({"kiln": "mat Oak base_tex=\"wood.png\""})).0;
    assert!(!t.contains("no file"), "{t}");
}

#[test]
fn a_sky_or_a_scene_of_a_shot_that_is_not_there_is_said() {
    let mut s = open("sky");
    let mut say = |l: &str| s.call("edit", &json!({ "kiln": l })).0;
    assert!(say("world hdri=studio_small").contains("! world: no file studio_small"));
    assert!(say("shot b frames=1..9 cam=Cam scene=night.kiln").contains("! shot b: no file night.kiln"));
    assert!(!say("world hdri=none").contains("no file"));
}

#[test]
fn a_constraint_on_nothing_is_said() {
    let mut s = open("con");
    let mut say = |l: &str| s.call("edit", &json!({ "kiln": l })).0;
    let t = say("con Lamp track_to target=TableTopp track=-y");
    assert!(t.contains("\n! con Lamp: no object 'TableTopp'; nearest: TableTop, "), "{t}");
    assert!(!say("con Lamp track_to target=TableTop track=-y").contains("no object"));
}

#[test]
fn a_new_empty_with_almost_a_name_there_is_is_said() {
    let mut s = open("slip");
    let mut say = |l: &str| s.call("edit", &json!({ "kiln": l })).0;
    assert!(say("obj TabelTop pos=0,0,1").contains("\n! TabelTop is new and empty; if TableTop was meant: undo"));
    assert!(!say("obj TableLeg3 pos=0,0,1").contains("was meant"));
    assert!(!say("obj Lampe pos=0,0,1\nadd part=mug name=Lampe").contains("was meant"));
}

#[test]
fn a_nonsense_key_gets_the_short_list() {
    let mut s = open("keys");
    for (l, key) in [
        ("mat Oak foo=1", "rough"),
        ("obj Lamp zzz=1", "parent"),
        ("light Key bogus=1", "power"),
        ("cam Cam foo=1", "lens"),
        ("render foo=1", "spp"),
        ("world foo=1", "hdri"),
        ("mesh Top foo=1", "size"),
        ("body Lamp active foo=1", "mass"),
        ("strip T color=#000 frames=1..9 foo=1", "fade"),
        ("timeline foo=1", "fps"),
        ("add part=cube foo=1", "bevel"),
        ("wobble A foo=1", "obj"),
    ] {
        let t = refused(&mut s, l);
        assert!(t.contains(key), "{l}: {t}");
        assert!(!t.contains("did you mean") && !t.contains("bpy"), "{l}: {t}");
        assert!(t.len() < 420, "{l}: {} bytes", t.len());
    }
}
