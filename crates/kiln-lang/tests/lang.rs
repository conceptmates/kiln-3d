//! Language-level tests: round trips over every statement, canonical idempotence, GBNF, errors.
use kiln_lang::*;

const SAMPLE: &str = r#"kiln 1
scene "demo shot" rev=3
timeline fps=24 frames=1..120
render mode=fast engine=cycles res=1280x720 pct=50 spp=16 transparent=true view=Standard look="AgX - Punchy" exposure=0.5 gamma=1.1 x={"eevee":{"taa":8}}
bloom threshold=0.8 strength=0.5 tint=1,0.9,0.8
world color=0.1,0.1,0.12 strength=0.6 hdri="//studio.exr" rot=0,0,40
extra blender "5.3.1"
extra text {"body":"KILN","size":1.3}
ramp bands constant 0:0.28,0.28,0.34 0.35:0.62,0.62,0.68 0.7:1,1,1
mat wood base=0.6,0.4,0.2 rough=0.7 base_tex="scene.glb#img:wood" base_tex_uv=1 base_tex_xf=0.5,0,90,2,2
mat glass base=1,1,1,0.2 rough=0 ior=1.45 transmission=1 alpha=blend cull=true
mat ink base=0,0,0 unlit=true
mat toonred base=0.9,0.2,0.2 toon=bands
mesh Table from "scene.glb#Table" mat=wood
mesh ball sphere r=0.5 seg=24 mat=glass,ink targets=smile,blink
mesh box cube
mesh ring torus minor=0.1 mat=toonred
obj Rig pos=0,0,1 tags=hero,"set A"
obj Table mesh=Table parent=Rig rot=0,0,90 scale=2,2,2
obj Hips parent=Rig
obj Spine parent=Hips pos=0,0,0.2
light Spot1 spot power=800 cone=30 blend=0.2 range=12 parent=Rig
obj Ball mesh=ball morph=0,0.5 hide=true outline=0.02 ink=ink outline_baked=true
obj Body mesh=box skin=Arm
light Key area power=250 color=1,0.93,0.85 radius=0 shape=rectangle size=1.2,0.8 spread=90 soft=0.4 pos=-1.8,-1,2.4 rot=58,0,-41.6
light Sun sun strength=4 angle=1.5 x={"note":1}
cam Camera lens=35 clip=0.05..500 fstop=2 focus=4.3 blades=6 pos=0,-6,1.6 rot=85,0,0
cam Top ortho=8 lens=50
skin Arm root=Hips joints=Hips,Spine
skin Imported from "scene.glb#skin:Armature" joints=Hips
clip Walk from "scene.glb#anim:Walk" bind=Armature:Rig
clip dof
track dof Camera.focus linear 0:4.3 59:3.5
track dof Camera.rot step 0:85,0,0 30:80,0,10
track dof Ball.morph cubic 0:0,0/0,0/0,0 10:1,0/1,0/0,0
shot one frames=1..60 cam=Camera
shot two frames=61..120 cam=Camera.001 scene="../other/scene.kiln" src=10
lineart Lines source=scene color=0.02,0.02,0.03 radius=0.003 crease=120 edges=contour,crease,intersection material=lineart_black
"#;

#[test]
fn sample_roundtrip_and_canonical() {
    let s = parse(SAMPLE).unwrap_or_else(|e| panic!("{e:?}"));
    let text = print(&s);
    let s2 = parse(&text).unwrap();
    assert_eq!(s, s2);
    assert_eq!(print(&s2), text);
    assert_eq!(text, SAMPLE, "the sample is written in canonical form");
    assert_eq!(s.objects.len(), 11);
    assert_eq!(s.rev, 3);
    let g = Grammar::parse(GRAMMAR).unwrap();
    assert_eq!(g.first_bad_line("stmt", &text[7..]), None);
    assert!(g.matches("root", &text));
}

#[test]
fn json_roundtrip() {
    let s = parse(SAMPLE).unwrap();
    let j = serde_json::to_string(&s).unwrap();
    let back: kiln_ir::Scene = serde_json::from_str(&j).unwrap();
    assert_eq!(back, s);
}

#[test]
fn lenient_input_is_canonicalised() {
    let src = "SCENE x\nmaterial red color=#ff0000 roughness = 0.25 metallic=1\nmesh b cube size=1 material=red\nobject B mesh=b location=[1, 2, 3] rotation=(90deg, 0, 1.5707964rad)\nlight L point energy=100\n";
    let out = canonical(src).unwrap();
    assert_eq!(
        out,
        "kiln 1\nscene x\ntimeline fps=30 frames=0..59\nrender mode=blender res=1920x1080\nworld color=0.0508,0.0508,0.0508 strength=1\nmat red base=1,0,0 metal=1 rough=0.25\nmesh b cube size=1 mat=red\nobj B mesh=b pos=1,2,3 rot=90,0,90\nlight L point power=100\n"
    );
}

#[test]
fn errors_point_at_the_problem() {
    let e = |src: &str| {
        parse(src)
            .unwrap_err()
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        e("mat red roughnes=0.4"),
        vec!["1:9: unknown key 'roughnes' for mat (did you mean 'rough'?)"]
    );
    assert_eq!(
        e("obj A pos=1,2"),
        vec!["1:11: pos needs 3 numbers, got 2 (pos=x,y,z)"]
    );
    assert_eq!(
        e("mat wood\nobj A mesh=wood"),
        vec!["2:12: unknown mesh 'wood' (declare it first, e.g. `mesh wood ...`)"]
    );
    assert_eq!(
        e("obj A\nobj A"),
        vec!["2:5: duplicate obj name 'A' (names are unique per kind; e.g. 'A.001')"]
    );
    assert_eq!(
        e("objct A"),
        vec!["1:1: unknown statement 'objct' (did you mean 'obj'? statements: kiln scene timeline render bloom world extra ramp shader mat mesh obj light cam skin clip track shot lineart tune tex geo comp bone pose ik con physics body cloth joint strands smoke liquid paint particles force rule water wave float move code)"]
    );
    // a line for `kiln edit` in a scene file: the way it goes, not the list of all statements
    let t = e("add part=person name=Mia");
    assert!(t[0].contains("`add` is an edit, no line of a scene file: kiln edit <file> 'add ..'") && !t[0].contains("statements:"), "{t:?}");
    assert_eq!(
        e("light S sun power=3"),
        vec!["1:13: sun uses strength= (Blender W/m²) or lux= (e.g. strength=4)"]
    );
    // stretches of a film
    let t = |l: &str| e(l).join("\n");
    assert_eq!(t("tune B frames=1..9 quality=2"), "1:20: tune has no quality= (fewer samples: spp=12; keys: frames spp poses)");
    assert_eq!(t("tune B frames=1..9 poses=32"), "1:26: poses=32 is no number of poses but a factor, 0.25 to 2 (poses=1.5 = half as many again as Kiln would take)");
    assert_eq!(t("tune B frames=1..9 spp=0"), "1:24: spp=0 is not from 1 to 1024 (samples of a pt frame; spp=auto leaves it to Kiln)");
    // more than the renderer takes would stop the film at that stretch
    assert!(t("tune B frames=1..9 spp=1025").starts_with("1:24: spp=1025 is not from 1 to 1024 ("));
    assert!(parse("kiln 1\nscene s\ntune B frames=1..9 spp=1024\n").is_ok());
    let own = "the .tune file beside the scene has the frames of Kiln's stretches";
    assert_eq!(t("tune B spp=24"), format!("1:1: tune B needs frames= (tune B frames=1..48 spp=24; {own})"));
    assert_eq!(t("tune B frames=9..1"), "1:1: frames=9..1 runs backwards (frames=1..9)");
    assert_eq!(t("tune B frames=1..9\ntune B frames=10..19"), "2:6: duplicate tune name 'B' (one line for each stretch)");
    assert!(t("render quality=high").contains("a pt film without it finds its own"));
    assert_eq!(
        e("obj Box cube"),
        vec!["1:9: unexpected 'cube' (obj takes key=value; for a primitive declare `mesh box cube` and use mesh=box)"]
    );
    assert_eq!(
        e("mesh m sphere size=2"),
        vec!["1:15: 'size' does not apply to this mesh (sphere takes r seg rings)"]
    );
    assert_eq!(
        e("clip c\ntrack c X.pos 0:1"),
        vec!["2:9: unknown obj 'X' (declare it first, e.g. `obj X ...`)"]
    );
    assert_eq!(
        e("obj X\nclip c\ntrack c X.pos 0:1"),
        vec!["3:15: pos needs 3 value(s) per key, got 1 (track <clip> <obj>.<prop> linear 0:0,0,0 30:0,0,1)"]
    );
    assert_eq!(
        e("obj A parent=B\nobj B parent=A"),
        vec![
            "0:0: obj A: parent cycle (break the cycle with parent=none)",
            "0:0: obj B: parent cycle (break the cycle with parent=none)"
        ]
    );
    assert_eq!(
        e("world color=\"x"),
        vec!["1:13: unterminated string (close it with \")"]
    );
}

#[test]
fn gbnf_file_is_current() {
    let g = gbnf_generate();
    if std::env::var("KILN_WRITE_GBNF").is_ok() {
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/kiln.gbnf"), &g).unwrap();
    }
    assert_eq!(
        g, GRAMMAR,
        "run with KILN_WRITE_GBNF=1 to refresh kiln.gbnf"
    );
    Grammar::parse(&g).unwrap();
}

#[test]
fn parse_print_speed_smoke() {
    let mut big = String::from("kiln 1\nscene big\nmat m base=0.5,0.5,0.5\n");
    for i in 0..5000 {
        big += &format!("mesh m{i} from \"scene.glb#N{i}\" mat=m\nobj N{i} mesh=m{i} pos={i},0.5,-1 rot=0,0,{}\n", i % 360);
    }
    let t = std::time::Instant::now();
    let s = parse(&big).unwrap();
    let out = print(&s);
    let ms = t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(s.objects.len(), 5000);
    assert_eq!(parse(&out).unwrap(), s);
    eprintln!("parse+print 10k lines: {ms:.1} ms");
}

/// Phase 1 IR fields round-trip through the text form, defaults stay unprinted.
#[test]
fn phase1_fields_roundtrip() {
    let src = r#"kiln 1
scene p1
mat m base=1,0,0 clearcoat=0.5 clearcoat_normal_scale=0.5 vertex_color=true base_tex="a.glb#img:x" base_tex_wrap=clamp base_tex_filter=nearest normal_tex="a.glb#img:n" normal_tex_wrap=mirror
mesh b cube size=1 mat=m
obj J mesh=b src="a.glb#Joint.001" pose_rot=10,0,0
obj K mesh=b pose_pos=0,0,0
light L point power=10 soft_falloff=false src="a.glb#Lamp"
cam C lens=35 sensor_height=20
"#;
    let s = parse(src).unwrap();
    let m = &s.materials[0];
    assert!(m.vertex_color && m.clearcoat_normal_scale == 0.5);
    assert_eq!(
        (m.tex[0].wrap, m.tex[0].filter, m.tex[1].wrap),
        (
            kiln_ir::Wrap::Clamp,
            kiln_ir::Filter::Nearest,
            kiln_ir::Wrap::Mirror
        )
    );
    let by = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap();
    let j = by("J");
    assert_eq!(j.src.as_ref().unwrap().frag, "Joint.001");
    assert!((j.pose.unwrap().rot[0] - 10f32.to_radians()).abs() < 1e-6);
    assert_eq!(by("K").pose, Some(Default::default()));
    let text = print(&s);
    assert!(text.contains(" vcol=true"), "{text}");
    assert!(
        text.contains(" base_tex_wrap=clamp base_tex_filter=nearest"),
        "{text}"
    );
    assert!(text.contains("obj K mesh=b pose_pos=0,0,0\n"), "{text}");
    assert!(text.contains(" soft_falloff=false"), "{text}");
    assert!(text.contains(" sensor_height=20"), "{text}");
    assert_eq!(parse(&text).unwrap(), s);
    assert_eq!(canonical(&text).unwrap(), text);
    let g = Grammar::parse(GRAMMAR).unwrap();
    assert!(g.matches("root", &text), "{text}");
    // defaults are not printed
    let plain = print(&parse("kiln 1\nscene d\nlight L point\ncam C\n").unwrap());
    assert!(!plain.contains("soft_falloff") && !plain.contains("sensor_height"));
}

/// `world sky=true` and `light ... sky=true`; a sky and a picture of one cannot both be there.
#[test]
fn a_real_sky_roundtrips() {
    let src = "kiln 1\nscene s\nworld strength=1.5 sky=true sky_dust=4\nlight Sun sun strength=1 sky=true\nlight L point sky=true\n";
    let s = parse(src).unwrap();
    assert_eq!(s.world.sky, Some(kiln_ir::Sky { dust: 4.0, ..Default::default() }));
    let text = print(&s);
    assert!(text.contains(" sky=true sky_dust=4"), "{text}");
    assert_eq!(text.matches("sky=true").count(), 2, "a point lamp has no sky: {text}");
    assert!(Grammar::parse(GRAMMAR).unwrap().matches("root", &text), "{text}");
    assert_eq!(parse(&text).unwrap(), s);
    assert!(parse(&src.replace(" sky=true sky_dust=4", "")).unwrap().world.sky.is_none());
    let e = |w: &str| parse(&src.replace("strength=1.5 sky=true", w)).unwrap_err()[0].to_string();
    assert!(e("hdri=\"a.hdr\" sky=true").contains("both make the sky"));
    assert!(e("strength=2").contains("sky_dust= needs sky="));
}

/// `world sky=true clouds=`: a word or the share of the sky, with what belongs to it.
#[test]
fn clouds_roundtrip() {
    let src = "kiln 1\nscene s\nworld sky=true clouds=few clouds_height=1200 clouds_wind=-4,2 clouds_seed=7\n";
    let s = parse(src).unwrap();
    let c = s.world.sky.unwrap().clouds.unwrap();
    assert_eq!(c, kiln_ir::Clouds { cover: 0.25, height: 1200.0, wind: [-4.0, 2.0], seed: 7 });
    let text = print(&s);
    assert!(text.contains(" sky=true clouds=few clouds_height=1200 clouds_wind=-4,2 clouds_seed=7"), "{text}");
    assert!(Grammar::parse(GRAMMAR).unwrap().matches("root", &text), "{text}");
    assert_eq!(parse(&text).unwrap(), s);
    let of = |w: &str| parse(&src.replace("clouds=few clouds_height=1200 clouds_wind=-4,2 clouds_seed=7", w));
    assert_eq!(of("clouds=0.35").unwrap().world.sky.unwrap().clouds.unwrap().cover, 0.35);
    assert!(print(&of("clouds=0.35").unwrap()).contains(" clouds=0.35\n"));
    assert!(of("clouds=none").unwrap().world.sky.unwrap().clouds.is_none());
    assert!(of("clouds=many").unwrap_err()[0].to_string().contains("clouds=broken"));
    assert!(of("clouds_height=900").unwrap_err()[0].to_string().contains("clouds_height= needs clouds="));
    assert!(parse("kiln 1\nscene s\nworld clouds=few\n").unwrap_err()[0].to_string().contains("clouds= needs sky="));
}

/// `world fog_over=A,B`: haze over the ground; the objects come later, and one in use is not removed.
#[test]
fn haze_over_the_ground_roundtrips() {
    let src = "kiln 1\nscene s\nworld fog=0.001 fog_height=40 fog_base=5 fog_over=Land,\"The Hill\"\nmesh g plane size=9\n\
               obj Land mesh=g\nobj \"The Hill\"\nobj Top mesh=g parent=\"The Hill\"\n";
    let mut s = parse(src).unwrap();
    let text = print(&s);
    assert!(text.contains(" fog_base=5 fog_over=Land,\"The Hill\""), "{text}");
    assert!(Grammar::parse(GRAMMAR).unwrap().matches("root", &text), "{text}");
    assert_eq!(parse(&text).unwrap(), s);
    let names: Vec<_> = s.below(&s.world.fog_over).iter().map(|i| s.object(*i).unwrap().name.as_str()).collect();
    assert_eq!(names, ["Land", "Top"]);
    let land = s.objects[0].id;
    let e = s.begin().remove(land).unwrap_err();
    assert!(e.to_string().contains("used by world (fog_over)"), "{e}");
    assert!(parse(&src.replace("fog_height=40 fog_base=5 ", "")).unwrap_err()[0].to_string().contains("fog_over= needs fog_height="));
    assert!(parse(&src.replace("=Land", "=Sea")).is_err());
    assert!(parse(&src.replace("fog_height=40", "fog_height=0")).unwrap().world.fog_over.is_empty());
}

/// `light X only=A,B`: the objects may come later, a rename follows, one that is not there is an error.
#[test]
fn lights_for_some_objects_roundtrip() {
    let src = "kiln 1\nscene s\nmesh b cube size=1\nlight Rim area power=10 only=Cat,\"The Hat\"\nobj Cat\nobj Ear mesh=b parent=Cat\n\
               obj \"The Hat\" mesh=b\nobj Floor mesh=b\n";
    let mut s = parse(src).unwrap();
    let names = |s: &kiln_ir::Scene| s.lit_only()[0].1.iter().map(|i| s.object(*i).unwrap().name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s), ["Ear", "The Hat"]);
    let text = print(&s);
    assert!(text.contains(" only=Cat,\"The Hat\""), "{text}");
    assert!(Grammar::parse(GRAMMAR).unwrap().matches("root", &text), "{text}");
    assert_eq!(parse(&text).unwrap(), s);
    s.objects.iter_mut().find(|o| o.name == "Cat").unwrap().name = "Dog".into();
    assert!(print(&s).contains(" only=Dog,"));
    assert!(parse(&src.replace("only=Cat", "only=Cow")).is_err());
    assert!(parse(&src.replace("only=Cat,\"The Hat\"", "only=none")).unwrap().lit_only().is_empty());
}

/// Per-object material overrides (`obj ... mat=a,b`) round-trip, resolve, and need a mesh.
#[test]
fn object_material_overrides_roundtrip() {
    let src =
        "kiln 1\nscene o\nmat a\nmat b\nmesh m cube mat=a,a\nobj A mesh=m\nobj B mesh=m mat=b\n";
    let s = parse(src).unwrap();
    let b = s.find(kiln_ir::Kind::Material, "b").unwrap();
    assert_eq!(s.objects[1].mats, vec![b]);
    assert!(s.objects[0].mats.is_empty());
    let text = print(&s);
    assert!(text.contains("obj B mesh=m mat=b\n"), "{text}");
    assert_eq!(parse(&text).unwrap(), s);
    let g = Grammar::parse(GRAMMAR).unwrap();
    assert!(g.matches("root", &text), "{text}");
    assert!(parse("kiln 1\nscene o\nmat a\nobj E mat=a\n").is_err());
    assert!(parse("kiln 1\nscene o\nmesh m cube\nobj B mesh=m mat=nope\n").is_err());
}

#[test]
fn ray_visibility_and_explicit_samples_roundtrip() {
    let src = "kiln 1\nscene s\nrender samples=64\nmesh m cube\nobj A mesh=m cast_shadow=off visible_camera=false\nobj B mesh=m\n";
    let s = parse(src).unwrap();
    assert!(s.render.spp_set && s.render.spp == 64);
    let a = s.objects.iter().find(|o| o.name == "A").unwrap();
    let b = s.objects.iter().find(|o| o.name == "B").unwrap();
    assert!(!a.shadow && !a.camera && b.shadow && b.camera);
    let out = print(&s);
    assert!(out.contains(" spp=64"), "{out}");
    assert!(out.contains("shadow=false camera=false"), "{out}");
    assert_eq!(print(&parse(&out).unwrap()), out);
    // default samples stay unprinted and unset
    let d = parse("kiln 1\nscene s\n").unwrap();
    assert!(!d.render.spp_set && !print(&d).contains("spp"));
    // cylinder/cone `seg=` is their `verts`
    let c = parse("kiln 1\nscene s\nmesh c cylinder seg=48\n").unwrap();
    assert!(matches!(
        c.meshes[0].src,
        kiln_ir::MeshSrc::Prim(kiln_ir::Prim::Cylinder { verts: 48, .. })
    ));
    // a non-default count needs no flag, so the IR round-trips exactly
    let n = parse("kiln 1\nscene s\nrender spp=32\n").unwrap();
    assert!(!n.render.spp_set && parse(&print(&n)).unwrap() == n);
    // a shadow flag change is a structural object change
    let mut s2 = s.clone();
    s2.objects
        .iter_mut()
        .find(|o| o.name == "B")
        .unwrap()
        .shadow = false;
    assert_eq!(kiln_ir::diff(&s, &s2).changes.len(), 1);
}

#[test]
fn unknown_key_lists_every_key_and_the_passthrough() {
    let e = parse("kiln 1\nscene s\nmesh m cube\nobj A mesh=m zzz=1\n").unwrap_err();
    let h = &e[0].hint;
    for k in ["outline_baked", "shadow", "camera", "mat", "pose_rot"] {
        assert!(h.contains(k), "{h}");
    }
    assert!(h.contains("x={\"bpy\""), "{h}");
    let e = parse("kiln 1\nscene s\nmat ink zzz=1\n").unwrap_err();
    assert!(
        e[0].hint.contains("<slot>_tex") && e[0].hint.len() < 900,
        "{}",
        e[0].hint
    );
}

#[test]
fn agent_near_misses_are_accepted() {
    // forms agents wrote in agent test v2 that the language used to reject
    let s = parse("kiln 1\nscene s\nlight Key type=area power=300 size=3\ncam Cam clip=0.1,1000\nmat m spec=0.3\n").unwrap();
    let key = s.objects.iter().find(|o| o.name == "Key").unwrap();
    match &key.kind {
        kiln_ir::ObjKind::Light(l) => {
            assert_eq!(l.kind, kiln_ir::LightKind::Area);
            assert_eq!(l.size, [3.0, 3.0]);
        }
        k => panic!("{k:?}"),
    }
    match &s.objects.iter().find(|o| o.name == "Cam").unwrap().kind {
        kiln_ir::ObjKind::Camera(c) => assert_eq!(c.clip, [0.1, 1000.0]),
        k => panic!("{k:?}"),
    }
    assert!((s.materials[0].specular - 0.3).abs() < 1e-6);
    // an existing positional type is replaced by type= (an edit merges keys into the line)
    let s = parse("kiln 1\nscene s\nlight Key point type=spot\n").unwrap();
    assert!(
        matches!(&s.objects[0].kind, kiln_ir::ObjKind::Light(l) if l.kind == kiln_ir::LightKind::Spot)
    );
    // view names in any case become Blender's
    let s = parse("kiln 1\nscene s\nrender view=standard look=none\n").unwrap();
    assert_eq!(
        (s.render.view.as_str(), s.render.look.as_str()),
        ("Standard", "None")
    );
}

#[test]
fn render_denoise_parse_print() {
    let d = parse("kiln 1\nscene s\nrender mode=pt\n").unwrap();
    assert_eq!(d.render.denoise, kiln_ir::Denoise::Oidn);
    assert!(!print(&d).contains("denoise"));
    for v in ["kiln", "off"] {
        let s = parse(&format!("kiln 1\nscene s\nrender mode=pt denoise={v}\n")).unwrap();
        assert_eq!(s.render.denoise.as_str(), v);
        let out = print(&s);
        assert!(out.contains(&format!(" denoise={v}")), "{out}");
        assert_eq!(parse(&out).unwrap(), s);
    }
    let e = parse("kiln 1\nscene s\nrender denoise=optix\n").unwrap_err();
    assert!(format!("{e:?}").contains("oidn"), "{e:?}");
}

#[test]
fn render_shutter_parse_print() {
    let d = parse("kiln 1\nscene s\nrender mode=pt\n").unwrap();
    assert_eq!(d.render.shutter, 0.0);
    assert!(!print(&d).contains("shutter"));
    for line in ["shutter=0.5", "motion_blur=0.5"] {
        let s = parse(&format!("kiln 1\nscene s\nrender mode=pt {line}\n")).unwrap();
        assert_eq!(s.render.shutter, 0.5);
        let out = print(&s);
        assert!(out.contains(" shutter=0.5"), "{out}");
        assert_eq!(parse(&out).unwrap(), s);
    }
    let s = parse("kiln 1\nscene s\nrender shutter=-1\n").unwrap();
    assert_eq!(s.render.shutter, 0.0);
}

#[test]
fn render_bounces_parse_print() {
    let s = parse("kiln 1\nscene s\nrender bounces=16\n").unwrap();
    assert_eq!(s.render.bounces, Some([16, 4, 16, 16, 16]));
    let out = print(&s);
    assert!(out.contains(" bounces=16"), "{out}");
    assert_eq!(parse(&out).unwrap(), s);
    let s = parse("kiln 1\nscene s\nrender bounces=8,2,6,8,4\n").unwrap();
    assert_eq!(s.render.bounces, Some([8, 2, 6, 8, 4]));
    let out = print(&s);
    assert!(out.contains(" bounces=8,2,6,8,4"), "{out}");
    assert_eq!(parse(&out).unwrap(), s);
    let e = parse("kiln 1\nscene s\nrender bounces=1,2\n").unwrap_err();
    assert!(format!("{e:?}").contains("1 or 5 numbers"), "{e:?}");
    // unset stays unprinted; the effective limits come from Scene::bounces
    let d = parse("kiln 1\nscene s\n").unwrap();
    assert!(d.render.bounces.is_none() && !print(&d).contains("bounces"));
    assert_eq!(d.bounces(), [12, 4, 4, 12, 8]);
}

#[test]
fn uniform_scale_and_hdri_none() {
    let s = parse("kiln 1\nscene s\nmesh m cube\nobj A mesh=m scale=2\n").unwrap();
    assert_eq!(s.objects[0].xf.scale, [2.0, 2.0, 2.0]);
    assert!(print(&s).contains("scale=2,2,2"), "{}", print(&s));
    let e = parse("kiln 1\nscene s\nobj A scale=1,2\n").unwrap_err();
    assert!(
        format!("{e:?}").contains("scale needs 3 or 1 numbers"),
        "{e:?}"
    );
    for h in ["none", "\"\"", "off"] {
        let s = parse(&format!("kiln 1\nscene s\nworld hdri={h}\n")).unwrap();
        assert!(s.world.hdri.is_none() && !print(&s).contains("hdri"), "{h}");
    }
    let s = parse("kiln 1\nscene s\nworld hdri=\"studio.exr\"\n").unwrap();
    assert_eq!(s.world.hdri.as_deref(), Some("studio.exr"));
    // world reflect= (unset = auto) round-trips
    let s = parse("kiln 1\nscene s\nworld reflect=0.5\n").unwrap();
    assert_eq!(s.world.reflect, Some(0.5));
    assert!(print(&s).contains(" reflect=0.5"), "{}", print(&s));
    assert!(!print(&parse("kiln 1\nscene s\n").unwrap()).contains("reflect"));
    // world fog= (render8): density turns it on, colour/aniso default to Blender's white scatter, g = 0
    let s = parse("kiln 1\nscene s\nworld fog=0.05 fog_aniso=0.7\n").unwrap();
    let fog = s.world.fog.unwrap();
    assert_eq!(
        (fog.density, fog.color, fog.anisotropy),
        (0.05, [1.0; 3], 0.7)
    );
    let p = print(&s);
    assert!(
        p.contains(" fog=0.05") && p.contains(" fog_aniso=0.7") && !p.contains("fog_color"),
        "{p}"
    );
    assert_eq!(parse(&p).unwrap().world.fog, s.world.fog);
    // fog_min= fog_max= (both): a fog box, corners sorted
    let s = parse("kiln 1\nscene s\nworld fog=0.1 fog_min=2,2,3 fog_max=-2,-2,0\n").unwrap();
    let b = s.world.fog.unwrap().bounds;
    assert_eq!(b, Some([[-2.0, -2.0, 0.0], [2.0, 2.0, 3.0]]));
    assert_eq!(parse(&print(&s)).unwrap().world.fog.unwrap().bounds, b);
    assert!(parse("kiln 1\nscene s\nworld fog=0\n")
        .unwrap()
        .world
        .fog
        .is_none());
    // mat bevel= (render8): radius in metres, 0 = off and not printed
    let s = parse("kiln 1\nscene s\nmat m bevel=0.004\nmat n\n").unwrap();
    assert_eq!((s.materials[0].bevel, s.materials[1].bevel), (0.004, 0.0));
    let p = print(&s);
    assert_eq!(p.matches("bevel=").count(), 1, "{p}");
    assert_eq!(parse(&p).unwrap().materials[0].bevel, 0.004);
}

#[test]
fn geo_lines_round_trip() {
    let src = "kiln 1\nscene g\nmesh ground plane size=20\nmesh pine cone r1=0 r2=0.5 depth=2 verts=8\nobj Ground mesh=ground\nobj Pine mesh=pine hide=true\n\
geo Trees scatter on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand\n\
geo Fence array inst=Pine count=12 step=0.5,0,0\n\
geo Ring tube path=circle r=2 res=48 thick=0.05\n\
geo Custom g=grid size_x=10 size_y=10 vx=8 vy=8\n\
geo Custom p=scatter mesh=g density=2 seed=1\n\
geo Custom r=random type=vector min=0,0,0 max=0,0,360 seed=4\n\
geo Custom t=object obj=Pine\n\
geo Custom i=instance points=p inst=t rot=p.rotation scale=0.5\n\
geo Custom out=transform geo=i rot=0,0,45\n";
    let s = parse(src).unwrap();
    let trees = s.objects.iter().find(|o| o.name == "Trees").unwrap();
    assert_eq!(trees.geo.as_ref().unwrap().nodes.len(), 7);
    let c = s.objects.iter().find(|o| o.name == "Custom").unwrap();
    assert_eq!(c.geo.as_ref().unwrap().out, "out");
    let out = print(&s);
    assert!(
        out.contains(
            "geo Trees scatter on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("geo Fence array inst=Pine count=12 step=0.5,0,0\n"),
        "{out}"
    );
    assert!(
        out.contains("geo Ring tube path=circle r=2 res=48 thick=0.05\n"),
        "{out}"
    );
    assert!(
        out.contains("geo Custom out=transform geo=i rot=0,0,45\n"),
        "{out}"
    );
    assert!(
        out.contains("geo Custom i=instance points=p inst=t rot=p.rotation scale=0.5\n"),
        "{out}"
    );
    assert_eq!(parse(&out).unwrap(), s);
    assert_eq!(print(&parse(&out).unwrap()), out);
    Grammar::parse(GRAMMAR).unwrap();
}

#[test]
fn geo_errors_say_what_fits() {
    let e = |src: &str| -> Vec<String> {
        parse(&format!("kiln 1\nscene g\nobj Pine\n{src}"))
            .unwrap_err()
            .iter()
            .map(|e| e.to_string())
            .collect()
    };
    let x = e("geo T scatter on=Ground inst=Pine");
    assert!(x[0].contains("no object 'Ground'"), "{x:?}");
    let x = e("geo T scater inst=Pine");
    assert!(x[0].contains("recipes: scatter array grid tube"), "{x:?}");
    let x = e("geo T a=gird");
    assert!(
        x[0].contains("unknown node kind 'gird'") && x[0].contains("grid"),
        "{x:?}"
    );
    let x = e("geo T a=grid size=3");
    assert!(x[0].contains("grid takes size_x size_y vx vy"), "{x:?}");
    let x = e("geo T a=grid\ngeo T b=transform geo=c");
    assert!(x[0].contains("no node 'c'"), "{x:?}");
    let x = e("geo T a=scatter\ngeo T b=instance points=a.rot");
    assert!(x[0].contains("outputs: points normal rotation"), "{x:?}");
    let x = e("geo T array inst=Pine\ngeo T a=grid");
    assert!(x[0].contains("already has a geo recipe"), "{x:?}");
}

#[test]
fn comp_lines_round_trip() {
    let src = "kiln 1\nscene c\nbloom threshold=0.9 strength=0.5 size=0.6\n\
comp e exposure ev=0.3\n\
comp k curves c=0:0,0.25:0.2,0.75:0.8,1:1\n\
comp m mix in=bloom b=k fac=0.4 blend=screen\n\
comp l lens dispersion=0.02\n";
    let s = kiln_lang::parse(src).unwrap();
    assert_eq!(s.render.comp.len(), 4);
    let out = kiln_lang::print(&s);
    // defaults dropped; `in=` kept only where it is not the previous node
    assert!(out.contains("comp e exposure ev=0.3\n"), "{out}");
    assert!(
        out.contains("comp m mix in=bloom b=k fac=0.4 blend=screen\n"),
        "{out}"
    );
    assert_eq!(kiln_lang::parse(&out).unwrap(), s);
    let g = kiln_lang::comp::graph(&s.render).unwrap();
    assert_eq!(g.nodes.len(), 5);
    assert_eq!(g.nodes[0].name, "bloom");
}

#[test]
fn comp_errors_say_what_fits() {
    let err = |src: &str| -> String {
        kiln_lang::parse(&format!("kiln 1\nscene c\n{src}\n")).unwrap_err()[0].to_string()
    };
    let e = err("comp g glare type=fog_glow strength=0.5");
    assert!(
        e.contains("E_COMP_UNSUPPORTED") && e.contains("type=bloom"),
        "{e}"
    );
    let e = err("comp m mix b=nope");
    assert!(e.contains("'nope'") && e.contains("render"), "{e}");
    let e = err("bloom strength=0.5\ncomp bloom exposure ev=1");
    assert!(e.contains("bloom line"), "{e}");
    let e = err("comp b blur size=4 kind=box");
    assert!(e.contains("kind"), "{e}");
}

#[test]
fn physics_lines_round_trip() {
    let src = "kiln 1\nscene s\nmesh c cube\nmesh p plane\nobj A mesh=c pos=0,0,3\nobj B mesh=c\nobj F mesh=p\nobj T mesh=p\n\
physics gravity=0,0,-1.62 substeps=20 frames=5..90 wind=1,0,0.5 gust=0.3 seed=7\n\
body A active shape=capsule mass=0.6 friction=0.2 bounce=0.7 damping=0.04,0.1 vel=0,1,0 spin=0,0,90 start=12\n\
body B animated friction=0.9\n\
body F passive shape=mesh\n\
cloth T silk pin=top/8,@A detail=0.02 density=0.2 thickness=0.002 self=false\n\
joint A spring to=B at=0,0,1 length=0.5 stiffness=40 damping=2 collide=true\n";
    let s = kiln_lang::parse(src).unwrap();
    assert!(s.has_phys());
    let out = kiln_lang::print(&s);
    assert_eq!(kiln_lang::parse(&out).unwrap(), s, "{out}");
    assert_eq!(kiln_lang::print(&kiln_lang::parse(&out).unwrap()), out);
    // only what was said is printed
    assert!(out.contains("\nbody F passive shape=mesh\n"), "{out}");
    let plain = kiln_lang::parse("kiln 1\nscene s\nmesh c cube\nobj A mesh=c\n").unwrap();
    assert!(!plain.has_phys());
    assert!(!kiln_lang::print(&plain).contains("phys"));
}

#[test]
fn physics_errors_say_what_fits() {
    let head = "kiln 1\nscene s\nmesh c cube\nobj A mesh=c\nobj E\n";
    let err = |l: &str| kiln_lang::parse(&format!("{head}{l}\n")).unwrap_err()[0].to_string();
    for (line, want) in [
        ("body Aa active", "unknown obj 'Aa'"),
        ("body A shape=bal", "bal"),
        ("body A mass=-1", "mass"),
        ("cloth A cotton pin=topp", "topp"),
        ("joint A hinge to=E", "body"),
        ("cloth A wool", "wool"),
    ] {
        let e = err(line);
        assert!(e.contains(want), "{line}: {e}");
    }
}

#[test]
fn material_translucency_parse_print() {
    let t = "kiln 1\nscene s\nmat leaf base=0.2,0.5,0.1 translucency=0.5\n\
             mat lamp translucency=0.4 translucency_color=1,0.8,0.6 translucency_tex=\"a.png\" translucency_color_tex=\"b.png\"\n";
    let s = kiln_lang::parse(t).unwrap();
    assert_eq!(
        (
            s.materials[0].translucency,
            s.materials[0].translucency_color
        ),
        (0.5, None)
    );
    assert_eq!(s.materials[1].translucency_color, Some([1.0, 0.8, 0.6]));
    assert_eq!(s.materials[1].tex.len(), 2);
    let printed = kiln_lang::print(&s);
    assert!(
        printed.contains("translucency=0.4") && printed.contains("translucency_color=1,0.8,0.6"),
        "{printed}"
    );
    assert_eq!(kiln_lang::parse(&printed).unwrap(), s);
}

#[test]
fn material_subsurface_parse_print() {
    let t = "kiln 1\nscene s\nmat skin subsurface=1\nmat wax subsurface=0.8 subsurface_radius=0.02,0.012,0.006 subsurface_anisotropy=0.5\n";
    let s = kiln_lang::parse(t).unwrap();
    assert_eq!(
        (s.materials[0].subsurface, s.materials[0].subsurface_radius),
        (1.0, kiln_ir::SKIN_RADIUS)
    );
    assert_eq!(
        (
            s.materials[1].subsurface_radius,
            s.materials[1].subsurface_anisotropy
        ),
        ([0.02, 0.012, 0.006], 0.5)
    );
    let printed = kiln_lang::print(&s);
    assert_eq!(
        printed.matches("subsurface_radius=").count(),
        1,
        "{printed}"
    );
    assert_eq!(kiln_lang::parse(&printed).unwrap(), s);
}

/// `mat volume=` makes a body of fog; `world fog=` with height, noise, drift and bounces.
#[test]
fn volume_and_height_fog_parse_print() {
    let t = "kiln 1\nscene s\nworld fog=0.05 fog_height=4 fog_base=0.5 fog_noise=0.7 fog_noise_size=3 fog_wind=0.5,0,0 fog_bounces=4\n\
             mat mist volume=0.4 volume_color=0.9,0.95,1 volume_aniso=0.5 volume_soft=0.3 volume_noise=1 volume_noise_size=0.8 volume_wind=0,0.2,0\n\
             mat plain rough=0.4\n";
    let s = parse(t).unwrap();
    let fg = s.world.fog.unwrap();
    assert_eq!((fg.height, fg.base, fg.noise.amount, fg.noise.size, fg.noise.wind), (4.0, 0.5, 0.7, 3.0, [0.5, 0.0, 0.0]));
    assert_eq!(s.world.fog_bounces, 4);
    let v = s.materials[0].volume.unwrap();
    assert_eq!((v.density, v.anisotropy, v.soft, v.noise.amount), (0.4, 0.5, 0.3, 1.0));
    assert!(s.materials[1].volume.is_none());
    let printed = kiln_lang::print(&s);
    let again = parse(&printed).unwrap();
    assert_eq!((again.world.clone(), again.materials.clone()), (s.world.clone(), s.materials.clone()), "{printed}");
    // the old short form stays short
    let old = kiln_lang::print(&parse("kiln 1\nscene s\nworld fog=0.05\n").unwrap());
    assert!(old.contains("fog=0.05") && !old.contains("fog_"), "{old}");
}

#[test]
fn subsurf_and_crease() {
    let base = "mesh c cube\n";
    for (line, l, a, w) in [
        ("obj a mesh=c subsurf=2", 2, 180.0, 1.0),
        ("obj a mesh=c subsurf=3 crease=30", 3, 30.0, 1.0),
        ("obj a mesh=c subsurf=1 crease=40,0.5", 1, 40.0, 0.5),
    ] {
        let s = parse(&format!("{base}{line}\n")).expect(line);
        let u = s.objects[0].subsurf.expect("subsurf");
        assert_eq!((u.levels, u.angle, u.crease), (l, a, w));
        assert!(print(&s).contains(line), "{}", print(&s));
    }
    assert!(parse("mesh c cube\nobj a mesh=c subsurf=0\n")
        .expect("off")
        .objects[0]
        .subsurf
        .is_none());
    for (line, say) in [
        ("subsurf=9", "0 to 6"),
        ("crease=30", "subsurf=2 crease=30"),
        ("subsurf=2 crease=200", "crease=30"),
        ("subsurf=2 crease=30,0.5,1", "crease=30"),
    ] {
        let e = parse(&format!("{base}obj a mesh=c {line}\n")).expect_err(line);
        assert!(e[0].hint.contains(say), "{line}: {:?}", e[0]);
    }
}

#[test]
fn uv_keys() {
    use kiln_ir::UvMap::{Auto, Box};
    for (line, want) in [("uv=box", Box(1.0)), ("uv=box,2.5", Box(2.5)), ("uv=auto", Auto)] {
        let line = format!("obj a mesh=c {line}");
        let s = parse(&format!("mesh c cube\n{line}\n")).expect(&line);
        assert_eq!(s.objects[0].uv, Some(want));
        assert!(print(&s).contains(&line), "{}", print(&s));
    }
    for line in ["uv=box,0", "uv=smart", "uv=auto,2"] {
        let e = parse(&format!("mesh c cube\nobj a mesh=c {line}\n")).expect_err(line);
        assert!(e[0].hint.contains("uv=auto"), "{line}: {:?}", e[0]);
    }
}

#[test]
fn disp_keys() {
    let base = "mesh c cube\n";
    let line = "obj a mesh=c disp=\"rock.png\" height=0.1,0.5 dice=2";
    let s = parse(&format!("{base}{line}\n")).expect(line);
    let d = s.objects[0].disp.as_ref().expect("disp");
    assert_eq!(
        (d.src.as_str(), d.height, d.mid, d.dice),
        ("rock.png", 0.1, 0.5, 2.0)
    );
    assert!(print(&s).contains(line), "{}", print(&s));
    let line = "obj a mesh=c disp=bump";
    let s = parse(&format!("{base}{line}\n")).expect(line);
    assert_eq!(s.objects[0].disp.as_ref().map(|d| d.height), Some(1.0));
    assert!(print(&s).contains(line), "{}", print(&s));
    for (line, say) in [
        ("height=0.1", "disp="),
        ("disp=\"a.png\" dice=0", "0.5 to 64"),
    ] {
        let e = parse(&format!("{base}obj a mesh=c {line}\n")).expect_err(line);
        assert!(e[0].hint.contains(say), "{line}: {:?}", e[0]);
    }
}

#[test]
fn camera_kinds_roundtrip() {
    let g = Grammar::parse(GRAMMAR).unwrap();
    for (line, want) in [
        ("lens=portrait sensor=super35", "lens=58.76805 sensor=24.89 sensor_height=18.66"),
        ("fov=90", "lens=18"),
        ("fov=90 fit=vertical", "lens=12 fit=vertical"),
        ("shift=0.1,-0.2", "shift=0.1,-0.2"),
        ("pano=equirect", "pano=equirect lat=-90..90 lon=-180..180"),
        ("pano=equirect lat=-30..50 lon=0..90", "pano=equirect lat=-30..50 lon=0..90"),
        ("pano=fisheye fov=200", "pano=fisheye fov=200"),
        ("pano=equisolid lens=8", "pano=equisolid fov=180 lens=8"),
        ("pano=mirror", "pano=mirror"),
        ("pano=face", "pano=face"),
        ("pano=cylinder tall=-0.5..1", "pano=cylinder lon=-180..180 tall=-0.5..1 radius=1"),
        ("stereo=toe ipd=0.1 pivot=left eyes=tb", "stereo=toe ipd=0.1 pivot=left eyes=tb"),
        ("pano=equirect stereo=offaxis spherical=true poles=60..75", "stereo=offaxis spherical=true poles=60..75"),
        ("ray=\"dir = vec3(x, y, -1.5)\"", "ray=\"dir = vec3(x, y, -1.5)\""),
    ] {
        let s = parse(&format!("kiln 1\nscene s\ncam C {line}\n")).unwrap_or_else(|e| panic!("{line}: {e:?}"));
        let out = print(&s);
        assert!(out.contains(want), "{line}: {out}");
        assert_eq!(parse(&out).unwrap(), s, "{line}");
        assert!(g.matches("root", &out), "{line}: {out}");
    }
    let bad = |line: &str| format!("{:?}", parse(&format!("kiln 1\nscene s\ncam C {line}\n")).unwrap_err());
    assert!(bad("lens=giant").contains("portrait"), "{}", bad("lens=giant"));
    assert!(bad("pano=poly k=1,2").contains("k needs 5 numbers"), "{}", bad("pano=poly k=1,2"));
    assert!(bad("ray=\"pos = vec3(1, 0, 0)\"").contains("dir"), "{}", bad("ray=\"pos = vec3(1, 0, 0)\""));
}

/// Glass without `base=` is clear; a colour that is written wins, and print writes what the scene holds.
#[test]
fn glass_without_a_base_is_clear() {
    let base = |l: &str| {
        let s = parse(&format!("kiln 1\nscene s\nmat m {l}\n")).unwrap_or_else(|e| panic!("{l}: {e:?}"));
        assert_eq!(parse(&print(&s)).unwrap(), s, "{l}");
        s.materials[0].base
    };
    let grey = kiln_ir::Material::new(kiln_ir::Id(1), "m").base;
    assert_eq!(base("transmission=1"), [1.0; 4]);
    assert_eq!(base("rough=0.1 transmission=0.5"), [1.0; 4]);
    assert_eq!(base("{ transmission = 0.9 }"), [1.0; 4]);
    assert_eq!(base("transmission=1 base=0.8,0.8,0.8"), grey, "a grey that is written stays");
    assert_eq!(base("base=0.1,0.3,0.1 transmission=1"), [0.1, 0.3, 0.1, 1.0]);
    assert_eq!(base("transmission=0"), grey);
    assert_eq!(base("{ transmission = 0 }"), grey);
    assert_eq!(base("rough=0.4"), grey);
}

/// `render round=`: by size, a radius, or off.
#[test]
fn rounded_edges_parse_print() {
    let round = |v: &str| parse(&format!("kiln 1\nscene s\nrender res=64x64 {v}\n")).map(|s| (s.render.round, print(&s)));
    assert_eq!(round("").unwrap().0, None);
    assert_eq!(round("round=off").unwrap().0, None);
    let (auto, text) = round("round=auto").unwrap();
    assert!(auto == Some(0.0) && text.contains(" round=auto"), "{text}");
    assert_eq!(parse(&text).unwrap().render.round, Some(0.0));
    let (four, text) = round("round=0.004").unwrap();
    assert!(four == Some(0.004) && text.contains(" round=0.004"), "{text}");
    assert!(round("round=soft").is_err());
}

/// `render far=`: the nearest that is right, metres, or off.
#[test]
fn the_far_picture_parses_and_prints() {
    let far = |v: &str| parse(&format!("kiln 1\nscene s\nrender res=64x64 {v}\n")).map(|s| (s.render.far, print(&s)));
    assert_eq!(far("far=off").unwrap().0, None);
    let (auto, text) = far("far=auto").unwrap();
    assert!(auto == Some(0.0) && text.contains(" far=auto"), "{text}");
    let (some, text) = far("far=120").unwrap();
    assert!(some == Some(120.0) && text.contains(" far=120"), "{text}");
    assert!(far("far=away").is_err());
    let fog = |v: &str| parse(&format!("kiln 1\nscene s\nrender far=auto {v}\n")).map(|s| (s.render.far_fog, print(&s)));
    assert_eq!(fog("far_fog=auto").unwrap().0, None);
    let (still, text) = fog("far_fog=still").unwrap();
    assert!(still == Some(true) && text.contains(" far_fog=still"), "{text}");
    assert_eq!(fog("far_fog=live").unwrap().0, Some(false));
}

/// `base=gold` is written back as its numbers; keys on the line win over the metal's own roughness.
#[test]
fn metals_by_name_and_uneven_gloss() {
    let mat = |l: &str| parse(&format!("kiln 1\nscene s\nmat m {l}\n"));
    for (name, base, rough) in kiln_ir::METALS {
        let s = mat(&format!("base={name}")).unwrap();
        let m = &s.materials[0];
        assert_eq!((m.base, m.metal, m.rough), ([base[0], base[1], base[2], 1.0], 1.0, rough), "{name}");
        assert_eq!(parse(&print(&s)).unwrap(), s, "{name}");
    }
    let own = mat("rough=0.6 base=gold vary=0.5").unwrap();
    assert_eq!((own.materials[0].rough, own.materials[0].metal, own.materials[0].vary), (0.6, 1.0, 0.5));
    assert!(print(&own).contains(" vary=0.5"), "{}", print(&own));
    assert!(!print(&mat("base=gold vary=0").unwrap()).contains("vary"), "0 is the default");
    // the shadow of glass (k118)
    let pane = mat("transmission=1 shadow=clear").unwrap();
    assert!(pane.materials[0].clear_shadow && print(&pane).contains(" shadow=clear"), "{}", print(&pane));
    assert_eq!(parse(&print(&pane)).unwrap(), pane);
    assert!(!print(&mat("transmission=1 shadow=full").unwrap()).contains("shadow"), "full is the default");
    assert!(mat("transmission=1 shadow=off").unwrap_err()[0].to_string().contains("clear"));
    let e = mat("base=golden").unwrap_err();
    assert!(e[0].to_string().contains("gold brass copper chrome"), "{}", e[0]);
}

/// Every error of a text, as printed.
fn errs_of(src: &str) -> Vec<String> {
    parse(src).unwrap_err().iter().map(|e| e.to_string()).collect()
}

#[test]
fn strands_may_come_before_their_object() {
    let a = parse("kiln 1\nscene s\nstrands Body count=1000 length=0.1\nmesh b sphere\nobj Body mesh=b\nstrands Body count=24\n").unwrap();
    let n: Vec<u32> = a.objects[0].strands.iter().map(|x| x.count).collect();
    assert_eq!(n, [1000, 24], "in the order of the file");
    let t = print(&a);
    assert!(t.contains("\nstrands Body count=1000 length=0.1\n"), "{t}");
    assert_eq!(parse(&t).unwrap(), a);
    // what cannot carry fur says so, wherever its line stands
    let dust = "particles Dust from=point rate=20 life=2\n";
    for src in [format!("strands Dust count=9\n{dust}"), format!("{dust}strands Dust count=9\n")] {
        let e = errs_of(&format!("kiln 1\nscene s\n{src}"));
        assert!(e.len() == 1 && e[0].contains("strands grow on a mesh, 'Dust' has none"), "{e:?}");
    }
    // a broken obj line is one error, not two
    let e = errs_of("kiln 1\nscene s\nstrands Body count=9\nmesh b sphere\nobj Body mesh=b pos=1,2\n");
    assert_eq!(e.len(), 1, "{e:?}");
}

#[test]
fn keys_that_would_do_nothing_are_errors() {
    let one = |line: &str, want: &str| {
        let e = errs_of(&format!("kiln 1\nscene s\nmesh b sphere\nobj Body mesh=b\n{line}\n"));
        assert!(e.len() == 1 && e[0].starts_with("5:") && e[0].contains(want), "{line}: {e:?}");
    };
    one("world fog_height=3", "fog_height= needs fog=");
    one("world fog_wind=1,0,0 fog_color=1,1,1", "fog_color= needs fog=");
    one("world fog=-1", "fog=-1 is below 0");
    one("world fog=0.1 fog_base=1", "fog_base= needs fog_height=");
    one("world fog=0.1 fog_min=0,0,0", "fog_min= needs fog_max=");
    one("mat n volume_soft=0.4", "volume_soft= needs volume=");
    one("mat n volume=-2", "volume=-2 is below 0");
    one("strands Body count=0", "count=0 is out of range (count is 1..2500000)");
    one("strands Body count=9000000", "count=9000000 is out of range");
    one("strands Body segs=16", "segs=16 is out of range (segs is 2..15)");
    one("strands Body near=0,0,0", "metres from the object's origin");
    one("strands Body guides=bob.hair droop=0.3", "droop= does nothing here: the guides bring length and direction");
    let bob = "\nstrands Body count=9 map=\"scalp.png\" guides=\"hair/bob.hair\" segs=12 random=0.1\n";
    let s = parse(&format!("kiln 1\nscene s\nmesh b sphere\nobj Body mesh=b{bob}")).unwrap();
    assert!(print(&s).contains(bob) && parse(&print(&s)).unwrap() == s, "{}", print(&s));
    let smoke = parse("kiln 1\nscene s\nmat v volume=6\nparticles P from=point rate=20 life=2 draw=fog mat=v\n").unwrap();
    assert!(print(&smoke).contains(" draw=fog") && parse(&print(&smoke)).unwrap() == smoke);
    // fog=0 turns the fog off and may leave its other keys on the line (`edit world fog=0`)
    let off = parse("kiln 1\nscene s\nworld fog=0 fog_height=3 fog_base=1 fog_bounces=2\nmat n volume=0 volume_soft=0.4\n").unwrap();
    assert!(off.world.fog.is_none() && off.materials[0].volume.is_none());
    // one budget for all strands of the scene; a line that takes some away is not counted
    let two = |more: &str| format!("kiln 1\nscene s\nmesh b sphere\nobj Body mesh=b\nstrands Body count=2000000\nstrands Body count=2000000 {more}\n");
    let e = errs_of(&two("segs=15"));
    assert!(e.len() == 1 && e[0].starts_with("6:") && e[0].contains("need about 10.1 GB of GPU memory, 3 GB is the most"), "{e:?}");
    parse(&two("near=0,0,0,0.1")).unwrap();
}

/// `toon=none` takes the bands off again; a ramp of that name is still a ramp.
#[test]
fn toon_none_is_no_toon() {
    let toon = |ramp: &str, v: &str| {
        let s = parse(&format!("kiln 1\nscene s\nramp {ramp} constant 0:0,0,0 0.5:1,1,1\nmat X base=1,0,0 toon={v}\n")).unwrap();
        (s.materials[0].toon.is_some(), kiln_lang::print(&s).contains("toon="))
    };
    assert_eq!(toon("bands", "none"), (false, false));
    assert_eq!(toon("bands", "bands"), (true, true));
    assert_eq!(toon("none", "none"), (true, true));
    // a wrong name is still a mistake
    let e = parse("kiln 1\nscene s\nmat X toon=nome\n").unwrap_err();
    assert!(e[0].to_string().contains("unknown ramp 'nome'"), "{e:?}");
}

/// The copyable lines of the looks guide are accepted by the parser.
#[test]
fn the_lines_of_looks_md_parse() {
    let doc = include_str!("../../../docs/LOOKS.md");
    let before = "kiln 1\nscene s\nmat fur\nmesh b sphere\nobj Body mesh=b\nobj Ground mesh=b\nobj X mesh=b\n";
    const KW: [&str; 14] = ["render", "bloom", "world", "ramp", "mat", "mesh", "obj", "light", "cam", "strands", "particles", "geo", "comp", "lineart"];
    let (mut n, mut bad) = (0, vec![]);
    for (i, l) in doc.lines().enumerate() {
        for code in l.split('`').skip(1).step_by(2) {
            let kw = code.split(' ').next().unwrap_or("");
            let whole = KW.contains(&kw) && code.contains('=');
            // shapes of a line, not lines: `obj X focus=<obj>`, `light ... rot=...`, `world reflect=`
            let shape = code.contains("...") || code.contains(['<', '|']) || code.split(' ').any(|w| w.ends_with('='));
            // over MCP only: `edit` turns a number of bands into a ramp
            if !whole || shape || code == "mat X toon=3" {
                continue;
            }
            n += 1;
            // the line replaces the one of the same name
            let head: Vec<&str> = code.split(' ').take(2).collect();
            let rest: Vec<&str> = before.lines().filter(|b| head[0] == "strands" || !b.starts_with(&format!("{} ", head.join(" ")))).collect();
            if let Err(e) = parse(&format!("{}\n{code}\n", rest.join("\n"))) {
                bad.push(format!("LOOKS.md:{}: {code}\n    {}", i + 1, e[0]));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(n > 20, "only {n} lines found: the filter is too strict");
}

#[test]
fn particles_do_not_copy_strands() {
    let src = |obj: &str| {
        format!("kiln 1\nscene s\nmesh b sphere\nobj Cat mesh=b\nobj Bare mesh=b\nparticles P from=point rate=20 life=2 inst={obj}\nstrands Cat count=9\n")
    };
    let e = errs_of(&src("Cat"));
    assert!(e.len() == 1 && e[0].starts_with("6:1: inst 'Cat' has strands, and particles are drawn without them"), "{e:?}");
    parse(&src("Bare")).unwrap();
}

#[test]
fn shots() {
    let on = |l: &str| format!("kiln 1\nscene t\nmesh c cube size=1\nobj Fox mesh=c\nobj Rabbit mesh=c\ncam C {l}\n");
    for (given, kept) in [
        ("shot=cu of=Rabbit angle=low side=left lens=85", "shot=closeup of=Rabbit angle=low side=left"),
        ("shot=two-shot of=Fox/Rabbit side=front", "shot=two_shot of=Fox/Rabbit side=front"),
        ("shot=two-shot of=Fox,Rabbit side=front", "shot=two_shot of=Fox/Rabbit side=front"),
        ("shot=portrait of=Fox", "shot=portrait of=Fox"),
        ("shot=landscape lens=20 blur=soft", "shot=landscape blur=soft lens=20"),
        ("shot=pov of=Fox,Rabbit fstop=2 focus=3", "shot=pov of=Fox/Rabbit fstop=2 focus=3"),
        ("lens=85 blur=strong sharp=Rabbit", "blur=strong sharp=Rabbit lens=85"),
        ("sharp=2.5 blades=6", "sharp=2.5"),
        ("shot=ots of=Rabbit over=Fox", "shot=over_shoulder of=Rabbit over=Fox"),
        ("shot=wide of=Rabbit side=-30 dutch=8 place=left when=12", "shot=wide of=Rabbit side=-30 dutch=8 place=left when=12"),
    ] {
        let s = kiln_lang::parse(&on(given)).unwrap();
        let t = kiln_lang::print(&s);
        assert!(t.contains(kept), "{given}: {t}");
        assert_eq!(kiln_lang::parse(&t).unwrap().objects, s.objects);
    }
    // names with a comma, a slash or a space
    let t = on("shot=two_shot of=\"Fox, old\"/\"a/b\"").replace("obj Fox ", "obj \"Fox, old\" ").replace("obj Rabbit ", "obj \"a/b\" ");
    let s = kiln_lang::parse(&t).unwrap();
    let s2 = kiln_lang::parse(&kiln_lang::print(&s)).unwrap();
    assert_eq!(s2.objects, s.objects);
    assert_eq!(kiln_lang::parse(&t.replace("\"/\"", "\",\"")).unwrap().objects, s.objects);
    let bad = |l: &str| format!("{:?}", kiln_lang::parse(&on(l)).unwrap_err());
    assert!(bad("shot=closeup").contains("needs of="));
    assert!(bad("shot=two_shot of=Fox").contains("Fox/Rabbit"));
    assert!(bad("shot=over_shoulder of=Fox").contains("over=Fox"));
    assert!(bad("shot=huge of=Fox").contains("extreme_wide"));
    assert!(bad("shot=wide of=Fox side=up").contains("front_left"));
    assert!(bad("shot=wide of=Wolf").contains("Wolf"));
}

/// No word of a camera line is read and forgotten.
#[test]
fn camera_words_that_were_dropped() {
    let head = "kiln 1\nscene s\nmesh m cube size=1\nobj Man mesh=m\n";
    let print = |l: &str| kiln_lang::print(&kiln_lang::parse(&format!("{head}{l}\n")).unwrap_or_else(|e| panic!("{l}: {e:?}")));
    assert!(print("cam C shot=full of=Man fov=90").contains(" lens=18"));
    assert!(!print("cam C fstop=2 sharp=none focus_obj=none").contains("none"));
    let e = kiln_lang::parse(&format!("{head}cam C side=left of=Man\n")).unwrap_err();
    assert!(e[0].to_string().contains("of= does nothing without shot="), "{e:?}");
}

#[test]
fn render_view_and_lut() {
    let on = |l: &str| kiln_lang::parse(&format!("kiln 1\nscene s\nrender {l}\n"));
    let s = on("view=aces lut=\"my film.cube\" lut_mix=0.6").unwrap();
    assert_eq!(s.render.view, "ACES 1.3");
    let t = kiln_lang::print(&s);
    assert!(t.contains("view=\"ACES 1.3\"") && t.contains("lut=\"my film.cube\" lut_mix=0.6"), "{t}");
    assert_eq!(kiln_lang::parse(&t).unwrap().render, s.render);
    assert_eq!(on("view=khronos").unwrap().render.view, "Khronos PBR Neutral");
    let s = on("lut=film.cube").unwrap();
    assert_eq!(s.render.lut.as_deref(), Some("film.cube"));
    assert!(!kiln_lang::print(&s).contains("lut_mix"));
    assert_eq!(on("lut=none").unwrap().render.lut, None);
    let e = on("view=acess").unwrap_err()[0].to_string();
    assert!(e.contains("no view 'acess'") && e.contains("AgX") && e.contains("\"ACES 1.3\"") && e.starts_with("3:13"), "{e}");
}

/// The reason is the name nobody knows, not the material on the same line.
#[test]
fn a_material_beside_an_unknown_mesh_is_not_the_mistake() {
    let e = |l: &str| kiln_lang::parse(&format!("kiln 1\nscene s\nmat Red base=1,0,0\n{l}\n")).unwrap_err().iter().map(|e| e.msg.clone()).collect::<Vec<_>>();
    assert_eq!(e("obj A mesh=nope mat=Red"), ["unknown mesh 'nope'"]);
    assert_eq!(e("obj A mat=Red"), ["mat= on an object without a mesh"]);
}

/// `joints=` with nothing behind it was written, and no command could open that file again.
#[test]
fn a_skin_needs_joints_and_a_rewrite_that_would_not_open_is_not_written() {
    let e = kiln_lang::parse("scene s\nskin S").unwrap_err();
    assert!(e.len() == 1 && e[0].msg.contains("needs joints=") && e[0].line == 2, "{e:?}");
    kiln_lang::parse("scene s\nobj Hip\nskin S joints=Hip").unwrap();
    use kiln_lang::filetext::{store, Denied, How};
    let p = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("rewrite-broken.kiln");
    let seen = "kiln 1\n# mine\nscene s\nobj Hip\n";
    std::fs::write(&p, seen).unwrap();
    let broken = "kiln 1\nscene s\nobj Hip\nskin S joints=\n";
    let r = store(&p, seen, "s", broken, How { anew: true, was: "" });
    assert!(matches!(r, Err(Denied::Broken(_)) | Err(Denied::Unkept(_))), "{:?}", r.is_ok());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), seen);
}

/// `mat=none` and `parent=none` take the material and the parent off; a thing that is called none is still found.
#[test]
fn none_takes_the_material_and_the_parent_off() {
    let head = "kiln 1\nscene s\nmat Red base=1,0,0\nmesh box cube size=1\nmesh red cube size=1 mat=Red\n";
    let read = |l: &str| kiln_lang::parse(&format!("{head}{l}\n")).unwrap();
    let was = "obj Kid mesh=box mat=Red parent=Top pos=0,0,2";
    // an edit of an object that has both
    let off = kiln_lang::edit::patch_line(was, "obj Kid mat=none parent=none").unwrap();
    let s = read(&format!("obj Top mesh=red\n{off}\nlight Lamp point power=9 parent=none\nobj Bare mesh=red mat=None"));
    let kid = s.objects.iter().find(|o| o.name == "Kid").unwrap();
    assert!(kid.mats.is_empty() && kid.parent.is_none() && kid.xf.pos == [0.0, 0.0, 2.0]);
    // it is as if the word was never there, and stays so
    let t = kiln_lang::print(&s);
    assert!(t.contains("\nobj Kid mesh=box pos=0,0,2\n") && !t.to_lowercase().contains("none"), "{t}");
    assert_eq!(s, read("obj Top mesh=red\nobj Kid mesh=box pos=0,0,2\nlight Lamp point power=9\nobj Bare mesh=red"));
    assert_eq!(kiln_lang::print(&kiln_lang::parse(&t).unwrap()), t);
    // a mesh gives up its own material, too
    assert_eq!(read("mesh c cube mat=none"), read("mesh c cube"));
    // so do particles and strands
    let own = |p: &str, m: &str| read(&format!("obj Top mesh=box\nparticles P from=point rate=20 life=2{p}{m}\nstrands Top count=9{m}"));
    assert_eq!(own(" parent=none", " mat=none"), own("", ""));
    // things with that name are names
    let s = read("mat none base=0,1,0\nobj none mesh=box\nobj Kid mesh=box mat=none parent=none");
    let kid = s.objects.iter().find(|o| o.name == "Kid").unwrap();
    assert!(kid.mats.len() == 1 && kid.parent.is_some());
    assert_eq!(kiln_lang::parse(&kiln_lang::print(&s)).unwrap(), s);
    // in a list of materials it is a name nobody knows
    let e = kiln_lang::parse(&format!("{head}obj A mesh=box mat=Red,none")).unwrap_err();
    assert!(e[0].msg.contains("unknown mat 'none'"), "{e:?}");
}

/// `tune=`, `spp=auto` and `tune` lines come out as they went in; an older scene prints as before.
#[test]
fn stretches_of_a_film() {
    let go = |t: &str| kiln_lang::print(&kiln_lang::parse(t).unwrap());
    let render = |t: &str| go(t).lines().find(|l| l.starts_with("render")).unwrap().to_string();
    assert!(!render("render mode=pt").contains("tune"));
    for on in ["auto", "off"] {
        let l = render(&format!("render mode=pt tune={on}"));
        assert!(l.contains(&format!(" tune={on}")) && render(&l) == l, "{l}");
    }
    assert!(render("render spp=64").contains(" spp=64") && !render("render spp=auto").contains("spp"));
    let s = kiln_lang::parse("render spp=auto").unwrap();
    assert_eq!((s.render.spp, s.render.spp_set), (64, false));

    let t = go("tune \"the dive\" frames=300..420 spp=32 poses=1.5\ntune B samples=24 range=-3..9\ntune C frames=1..2 spp=auto");
    let said: Vec<&str> = t.lines().filter(|l| l.starts_with("tune")).collect();
    let (dive, b, c) = (said[0], said[1], said[2]);
    assert!(dive == "tune \"the dive\" frames=300..420 spp=32 poses=1.5", "{dive}");
    assert_eq!((b, c, go(&t)), ("tune B frames=-3..9 spp=24", "tune C frames=1..2", t.clone()));

    // a changed stretch is a change, and one key changes alone
    let (a, z) = (kiln_lang::parse(&t).unwrap(), kiln_lang::parse(&t.replace("spp=24", "spp=16")).unwrap());
    assert_eq!(kiln_ir::diff(&a, &z).changes, [kiln_ir::Change::Render]);
    assert_eq!(kiln_lang::edit::patch_line(dive, "tune \"the dive\" poses=1").unwrap().matches("spp=32").count(), 1);
}

/// Sheen, coat colour, thin film and the rest: read, written, read again; a plain material has none of them.
#[test]
fn material_layers_parse_print() {
    let t = "kiln 1\nscene s\nmat plain rough=0.4\nmat silk sheen=0.7 sheen_rough=0.3 sheen_tint=1,0.8,0.6\n\
             mat paint clearcoat=1 coat_color=1,0.5,0.2 clearcoat_ior=1.6 clearcoat_dark=0\n\
             mat soap film=380 film_ior=1.33 film_weight=0.5\nmat prism transmission=1 dispersion=0.4 glass_depth=0.05\nmat clay diffuse_rough=1\n";
    let s = kiln_lang::parse(t).unwrap();
    assert!(s.materials[0].layers.is_none());
    let l = |i: usize| **s.materials[i].layers.as_ref().unwrap();
    assert_eq!((l(1).sheen, l(1).sheen_rough, l(1).sheen_color), (0.7, 0.3, [1.0, 0.8, 0.6]));
    assert_eq!((l(2).coat_color, l(2).coat_ior, l(2).coat_dark), ([1.0, 0.5, 0.2], 1.6, Some(0.0)));
    assert_eq!((l(3).film, l(3).film_ior, l(3).film_weight), (380.0, 1.33, 0.5));
    assert_eq!((l(4).dispersion, l(4).glass_depth, l(5).diffuse_rough), (0.4, 0.05, 1.0));
    let printed = kiln_lang::print(&s);
    assert_eq!(kiln_lang::parse(&printed).unwrap(), s, "{printed}");
    let e = kiln_lang::parse("kiln 1\nscene s\nmat m film_ior=1.4\n").unwrap_err();
    assert!(e[0].to_string().contains("needs film="), "{}", e[0]);
}

/// `mat X openpbr`: the specification's names, defaults and units become Kiln's keys.
#[test]
fn an_openpbr_material_becomes_kiln_keys() {
    let one = |keys: &str| kiln_lang::parse(&format!("kiln 1\nscene s\nmat m {keys}\n")).map(|s| s.materials[0].clone());
    // the defaults of the specification, not Blender's
    let m = one("openpbr").unwrap();
    assert_eq!((m.base, m.rough, m.ior, m.metal, m.specular), ([0.8, 0.8, 0.8, 1.0], 0.3, 1.5, 0.0, 1.0));
    assert!(m.layers.is_none());
    let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-4 * b.abs().max(1.0), "{a} is not {b}");
    // lengths are centimetres, the film micrometres, light nits
    let m = one("openpbr subsurface_weight=1 subsurface_color=0.9,0.6,0.4 subsurface_radius=2 emission_luminance=1366 emission_color=1,0.5,0").unwrap();
    assert_eq!((m.subsurface, m.base), (1.0, [0.9, 0.6, 0.4, 1.0]));
    [0.02, 0.01, 0.005].iter().zip(m.subsurface_radius).for_each(|(w, g)| near(g, *w));
    near(m.emit_strength, 2.0);
    assert_eq!(m.emit, [1.0, 0.5, 0.0]);
    let m = one("openpbr coat_weight=1 coat_color=1,0.5,0.2 fuzz_weight=0.5 thin_film_weight=1 thin_film_thickness=0.4").unwrap();
    let l = m.layers.unwrap();
    assert_eq!((m.clearcoat, m.clearcoat_rough, l.coat_ior, l.coat_dark, l.coat_color), (1.0, 0.0, 1.6, Some(1.0), [1.0, 0.5, 0.2]));
    assert_eq!((l.sheen, l.film_ior), (0.5, 1.4));
    near(l.film, 400.0);
    let m = one("openpbr transmission_weight=1 transmission_color=0.5,0.8,0.6 transmission_depth=10 transmission_dispersion_scale=1 transmission_dispersion_abbe_number=40").unwrap();
    let l = m.layers.unwrap();
    assert_eq!((m.transmission, m.base), (1.0, [0.5, 0.8, 0.6, 1.0]));
    near(l.glass_depth, 0.1);
    near(l.dispersion, 0.5);
    // twice the mirror light seen straight on: 0.04 becomes 0.08
    let m = one("openpbr specular_weight=2").unwrap();
    near(((m.ior - 1.0) / (m.ior + 1.0)).powi(2), 0.08);
    // half as wide one way: Blender's two widths have the same ratio
    let m = one("openpbr specular_roughness_anisotropy=0.45").unwrap();
    near(1.0 - 0.9 * m.aniso, 0.55);
    // Kiln's own keys and graphs work beside them and go first
    let m = one("openpbr { rough = noise(obj, 3) } rough=0.7 bevel=0.01 geometry_opacity=0.5").unwrap();
    assert_eq!((m.rough, m.bevel, m.base[3], m.alpha), (0.7, 0.01, 0.5, kiln_ir::AlphaMode::Blend));
    assert!(m.graph.is_some());
    // what Kiln cannot do is said, with the place and what to write instead
    let e = one("openpbr geometry_thin_walled=true").unwrap_err();
    assert!(e[0].to_string().contains("Kiln has no geometry_thin_walled"), "{}", e[0]);
    let e = one("openpbr base_color=0.1,0.2,0.3 base_color=0.1,0.2,0.3 fuzz_weigt=1").unwrap_err();
    assert_eq!(e.len(), 2, "{e:?}");
    // written back in Kiln's words
    let s = kiln_lang::parse("kiln 1\nscene s\nmat m openpbr fuzz_weight=1 coat_weight=0.5 thin_film_weight=0.3\n").unwrap();
    let t = kiln_lang::print(&s);
    assert!(!t.contains("openpbr") && t.contains("sheen=1"), "{t}");
    assert_eq!(kiln_lang::parse(&t).unwrap(), s);
}
