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
light Key area power=250 color=1,0.93,0.85 radius=0 shape=rectangle size=1.2,0.8 pos=-1.8,-1,2.4 rot=58,0,-41.6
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
        vec!["1:1: unknown statement 'objct' (did you mean 'obj'? statements: kiln scene timeline render bloom world extra ramp mat mesh obj light cam skin clip track shot lineart tex geo comp bone pose ik con physics body cloth joint particles force rule move code)"]
    );
    assert_eq!(
        e("light S sun power=3"),
        vec!["1:13: sun uses strength= (Blender W/m²) or lux= (e.g. strength=4)"]
    );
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
    assert_eq!((s.materials[0].translucency, s.materials[0].translucency_color), (0.5, None));
    assert_eq!(s.materials[1].translucency_color, Some([1.0, 0.8, 0.6]));
    assert_eq!(s.materials[1].tex.len(), 2);
    let printed = kiln_lang::print(&s);
    assert!(printed.contains("translucency=0.4") && printed.contains("translucency_color=1,0.8,0.6"), "{printed}");
    assert_eq!(kiln_lang::parse(&printed).unwrap(), s);
}

#[test]
fn material_subsurface_parse_print() {
    let t = "kiln 1\nscene s\nmat skin subsurface=1\nmat wax subsurface=0.8 subsurface_radius=0.02,0.012,0.006 subsurface_anisotropy=0.5\n";
    let s = kiln_lang::parse(t).unwrap();
    assert_eq!((s.materials[0].subsurface, s.materials[0].subsurface_radius), (1.0, kiln_ir::SKIN_RADIUS));
    assert_eq!((s.materials[1].subsurface_radius, s.materials[1].subsurface_anisotropy), ([0.02, 0.012, 0.006], 0.5));
    let printed = kiln_lang::print(&s);
    assert_eq!(printed.matches("subsurface_radius=").count(), 1, "{printed}");
    assert_eq!(kiln_lang::parse(&printed).unwrap(), s);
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
