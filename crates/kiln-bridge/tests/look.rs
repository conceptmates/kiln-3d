//! Pixel-value checks against a real Blender (GPU): `cargo test -p kiln-bridge --test look --
//! --include-ignored`. Skip (pass) when Blender is not installed.
use kiln_bridge::session::{find_blender, BlenderSession, SessionCfg};
use std::path::{Path, PathBuf};

fn session(tag: &str) -> Option<(BlenderSession, PathBuf)> {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return None;
    }
    let work = std::env::temp_dir().join(format!("kiln-look-{tag}-{}", std::process::id()));
    let cfg = SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    };
    Some((BlenderSession::start(cfg).unwrap(), work))
}

/// 8-bit RGB of pixel (x, y from the top) of a PNG, read raw (no colour conversion) in Blender.
fn pixel(ss: &mut BlenderSession, png: &Path, x: u32, y: u32) -> [i64; 3] {
    let code = format!(
        "im = D.images.load(r'{}'); im.colorspace_settings.name = 'Non-Color'\nw, h = im.size; i = ((h - 1 - {y}) * w + {x}) * 4\npx = im.pixels[i:i + 3]; D.images.remove(im)\nRESULT = [round(c * 255) for c in px]",
        png.display()
    );
    let r = ss.run_bpy(&code).unwrap();
    let v: Vec<i64> = r["result"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"))
        .iter()
        .map(|c| c.as_i64().unwrap())
        .collect();
    [v[0], v[1], v[2]]
}

const FLAT: &str = r#"kiln 1
scene c
timeline fps=24 frames=1..1
render mode=blender res=64x64 view=standard
world color=0,0,0 strength=0
mat hot base=0,0,0 rough=1 emit=#ff4000 emit_strength=1
mesh Card plane size=4 mat=hot
obj Card mesh=Card pos=0,0,0
cam Cam lens=50 pos=0,0,5 rot=0,0,0
"#;

/// Colour path: `emit=#ff4000` (sRGB hex) under `view=standard` (lower case, as agents type it)
/// renders as #ff4000, the same pixels a plain bpy script gets for that colour.
#[test]
#[ignore = "needs Blender + GPU"]
fn hex_colour_renders_as_asked_and_matches_plain_bpy() {
    let Some((mut ss, work)) = session("hex") else {
        return;
    };
    let s = kiln_lang::parse(FLAT).unwrap();
    assert_eq!(s.render.view, "Standard");
    let l = ss.load(&s, Path::new(".")).unwrap();
    assert!(l.warn.is_empty(), "{:?}", l.warn);
    let v = ss
        .run_bpy("RESULT = C.scene.view_settings.view_transform")
        .unwrap();
    assert_eq!(v["result"], "Standard", "{v}");
    let k = ss.render(&[1], "eevee", 4, &work.join("k")).unwrap();
    let kp = pixel(&mut ss, &k.files[0], 32, 32);
    // the same card from a plain bpy script: Blender's own sRGB -> linear for the hex value
    let plain = format!(
        r#"import bpy
sc = bpy.data.scenes.new('plain')
sc.render.engine = 'BLENDER_EEVEE'; sc.eevee.taa_render_samples = 4
sc.render.resolution_x = sc.render.resolution_y = 64; sc.render.resolution_percentage = 100
sc.view_settings.view_transform = 'Standard'; sc.view_settings.look = 'None'
w = bpy.data.worlds.new('w'); w.use_nodes = True; w.node_tree.nodes['Background'].inputs[1].default_value = 0; sc.world = w
bpy.ops.mesh.primitive_plane_add(size=4); p = C.active_object
for c in p.users_collection: c.objects.unlink(p)
sc.collection.objects.link(p)
m = bpy.data.materials.new('plain_hot'); m.use_nodes = True; b = m.node_tree.nodes['Principled BSDF']
lin = [((c / 255 + 0.055) / 1.055) ** 2.4 if c / 255 > 0.04045 else c / 255 / 12.92 for c in (255, 64, 0)]
b.inputs['Base Color'].default_value = (0, 0, 0, 1); b.inputs['Roughness'].default_value = 1
b.inputs['Emission Color'].default_value = (*lin, 1); b.inputs['Emission Strength'].default_value = 1
p.data.materials.append(m)
cd = bpy.data.cameras.new('c'); cam = bpy.data.objects.new('c', cd); cam.location = (0, 0, 5); sc.collection.objects.link(cam); sc.camera = cam
sc.render.filepath = r'{}'
bpy.ops.render.render(write_still=True, scene=sc.name)
"#,
        work.join("plain.png").display()
    );
    ss.run_bpy(&plain).unwrap();
    let pp = pixel(&mut ss, &work.join("plain.png"), 32, 32);
    let want = [255, 64, 0];
    for i in 0..3 {
        assert!((kp[i] - want[i]).abs() <= 2, "kiln {kp:?} vs #ff4000");
        assert!(
            (kp[i] - pp[i]).abs() <= 1,
            "kiln {kp:?} vs plain bpy {pp:?}"
        );
    }
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

const TOON: &str = r#"kiln 1
scene t
timeline fps=24 frames=1..1
render mode=blender res=96x96 view=Standard
world color=0,0,0 strength=0
ramp bands constant 0:0.2,0.2,0.2 0.5:1,1,1
mat toon base=1,1,1 toon=bands
mat ink base=0,0,0 cull=true unlit=true
mesh Box cube size=1 mat=toon
obj A mesh=Box pos=0,0,0.5 outline=0.06 ink=ink
light Sun sun strength=3 rot=0,0,0
cam Cam lens=50 pos=0,0,6 rot=0,0,0
"#;

/// Toon outline: the inverted-hull ink never shadows its own object, so a face lit head-on by
/// the sun renders in the bright band (it rendered in the dark band before: agent test v2 toon).
#[test]
#[ignore = "needs Blender + GPU"]
fn outline_hull_casts_no_shadow_on_its_object() {
    let Some((mut ss, work)) = session("toon") else {
        return;
    };
    let s = kiln_lang::parse(TOON).unwrap();
    ss.load(&s, Path::new(".")).unwrap();
    let r = ss.render(&[1], "eevee", 8, &work.join("t")).unwrap();
    let top = pixel(&mut ss, &r.files[0], 48, 48);
    assert!(
        top.iter().all(|c| *c >= 230),
        "top face {top:?} is in the shadow band"
    );
    // the object's own shadow flag still works: hide it from shadows and from the camera
    let v = ss
        .run_bpy("m = D.objects['A'].material_slots[1].material; RESULT = [m.use_transparent_shadow, D.objects['A'].visible_shadow]")
        .unwrap();
    assert_eq!(v["result"], serde_json::json!([true, true]), "{v}");
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

const COLOURS: &str = r#"kiln 1
scene c
timeline fps=24 frames=1..1
render mode=blender res=32x32 look=contrast
world color=0.05,0.06,0.08 strength=1
mat lin base=0.18,0.18,0.22 rough=0.8
mat hex base=#2e2e38 emit=#ff4000 emit_strength=1
mesh A cube size=1 mat=lin
mesh B cube size=1 mat=hex
obj A mesh=A
obj B mesh=B pos=2,0,0
light K area power=100 color=1,0.92,0.82 pos=0,0,3
light T area power=100 temp=3200 pos=2,0,3
cam Cam lens=50 pos=0,-6,0 rot=90,0,0
"#;

/// Colour round trip, IR to Blender: linear numbers arrive unchanged, `#rrggbb` arrives as its
/// sRGB-decoded linear value (as Blender's own colour picker stores it), light colour and kelvin
/// tint, world colour, and the short look name (agent test v4: tints read weak under AgX).
#[test]
#[ignore = "needs Blender + GPU"]
fn colours_reach_blender_unchanged() {
    let Some((mut ss, work)) = session("rt") else {
        return;
    };
    let s = kiln_lang::parse(COLOURS).unwrap();
    let l = ss.load(&s, Path::new(".")).unwrap();
    assert!(l.warn.is_empty(), "{:?}", l.warn);
    let r = ss
        .run_bpy(
            r#"import bpy
D = bpy.data
def bsdf(n):
    return [x for x in D.materials['kiln:' + n].node_tree.nodes if x.type == 'BSDF_PRINCIPLED'][0]
bg = [x for x in C.scene.world.node_tree.nodes if x.type == 'BACKGROUND'][0]
RESULT = {'lin': list(bsdf('lin').inputs['Base Color'].default_value)[:3],
  'hex': list(bsdf('hex').inputs['Base Color'].default_value)[:3],
  'emit': list(bsdf('hex').inputs['Emission Color'].default_value)[:3],
  'K': list(D.objects['K'].data.color), 'T': list(D.objects['T'].data.color),
  'world': list(bg.inputs[0].default_value)[:3], 'look': C.scene.view_settings.look}"#,
        )
        .unwrap();
    let v = &r["result"];
    let hex = kiln_lang::num::hex_to_linear("#2e2e38").unwrap();
    let emit = kiln_lang::num::hex_to_linear("#ff4000").unwrap();
    let want: [(&str, [f32; 3]); 6] = [
        ("lin", [0.18, 0.18, 0.22]),
        ("hex", [hex[0], hex[1], hex[2]]),
        ("emit", [emit[0], emit[1], emit[2]]),
        ("K", [1.0, 0.92, 0.82]),
        ("T", kiln_ir::kelvin_rgb(3200.0)),
        ("world", [0.05, 0.06, 0.08]),
    ];
    for (k, w) in want {
        let got: Vec<f64> = v[k]
            .as_array()
            .unwrap_or_else(|| panic!("{r}"))
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect();
        for i in 0..3 {
            assert!(
                (got[i] - w[i] as f64).abs() < 1e-4,
                "{k}: blender {got:?} vs kiln {w:?}"
            );
        }
    }
    assert!((hex[0] - 0.0273).abs() < 1e-4, "{hex:?}"); // sRGB 46/255 decoded
    assert_eq!(v["look"], "AgX - Medium High Contrast", "{r}");
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// One glTF node behind two IR meshes keeps two material sets. Agent test v5 product r2: a
/// backdrop given its own `mesh .. from scene.glb#WallSide mat=sky` (and `obj X mat=`, lowered to
/// a mesh copy) still shared the wall's bpy mesh, so the emissive sky landed on every wall (:257,
/// :274). The bridge now gives each IR mesh its own datablock (Blender `ID.copy`).
#[test]
#[ignore = "needs Blender + GPU"]
fn shared_gltf_node_keeps_per_mesh_materials() {
    let Some((mut ss, work)) = session("mesh") else {
        return;
    };
    std::fs::create_dir_all(&work).unwrap();
    let glb = work.join("box.glb");
    // the glTF comes from a separate Blender (factory scene, a cube named Box)
    let exe = find_blender(None).unwrap();
    let py = format!(
        "import bpy\nbpy.ops.mesh.primitive_cube_add()\nbpy.context.object.name = 'Box'\nbpy.ops.export_scene.gltf(filepath=r'{}', export_format='GLB', use_selection=True)",
        glb.display()
    );
    let st = std::process::Command::new(&exe)
        .args(["-b", "--factory-startup", "--python-expr", &py])
        .output()
        .unwrap();
    assert!(glb.is_file(), "{}", String::from_utf8_lossy(&st.stderr));
    let src = r#"kiln 1
scene m
timeline fps=24 frames=1..1
render mode=blender res=64x64
mat a base=1,0,0
mat b base=0,0,1
mesh Box from "box.glb#Box" mat=a
mesh Panel from "box.glb#Box" mat=b
obj A mesh=Box pos=-3,0,0
obj B mesh=Box mat=b pos=0,0,0
obj C mesh=Panel pos=3,0,0
cam Cam lens=35 pos=0,-12,0 rot=90,0,0
"#;
    let s = kiln_lang::parse(src).unwrap();
    let l = ss.load(&s.lower_mat_overrides(), &work).unwrap();
    assert!(l.warn.is_empty(), "{:?}", l.warn);
    let r = ss
        .run_bpy(
            "import bpy\nRESULT = {n: [bpy.data.objects[n].data.name] + [s.material.name for s in bpy.data.objects[n].material_slots] for n in 'ABC'}",
        )
        .unwrap();
    let v = &r["result"];
    let mat = |n: &str| v[n][1].as_str().unwrap_or("").to_string();
    assert_eq!(
        (mat("A"), mat("B"), mat("C")),
        ("kiln:a".into(), "kiln:b".into(), "kiln:b".into()),
        "{r}"
    );
    assert_ne!(v["A"][0], v["C"][0], "{r}");
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// A material graph that says what the plain material says draws the same picture: the material's own values, emission,
/// cut-outs, unlit, toon and translucent materials, one file as colour and as numbers.
#[test]
#[ignore = "needs Blender + GPU; run it alone on the graphics card"]
fn graphs_draw_what_the_plain_material_draws_in_eevee() {
    graphs_draw_what_the_plain_material_draws("eevee");
}
#[test]
#[ignore = "needs Blender + GPU; run it alone on the graphics card"]
fn graphs_draw_what_the_plain_material_draws_in_cycles() {
    graphs_draw_what_the_plain_material_draws("cycles");
}
fn graphs_draw_what_the_plain_material_draws(engine: &str) {
    let Some((mut ss, work)) = session(&format!("graphs-{engine}")) else {
        return;
    };
    // a 4 x 4 picture with greys and colours
    let mut bmp = b"BM\x66\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x04\0\0\0\x04\0\0\0\x01\0\x18\0\0\0\0\0\x30\0\0\0".to_vec();
    bmp.resize(54, 0);
    bmp.extend((0..48u32).map(|i| (40 + i * 37 % 200) as u8));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a.bmp"), bmp).unwrap();
    let scene = |mat: &str| {
        let t = format!(
            "kiln 1\nscene g\ntimeline fps=24 frames=1..1\nrender mode=blender res=96x96 view=standard\nworld color=0.4,0.45,0.5\n\
             ramp R constant 0:#404040 0.4:#ffffff\nmat {mat}\nmat back base=0.1,0.5,0.2 rough=1\nmesh S sphere r=0.7 mat=m\nmesh W cube size=1 mat=back\n\
             obj S mesh=S pos=0,0,0\nobj W mesh=W pos=0,2,0 scale=6,0.1,1.2\ncam Cam lens=50 pos=0,-4,0.5 rot=83,0,0\nlight Key sun strength=3 rot=50,0,-30\n"
        );
        kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"))
    };
    let own = "base=0.8,0.3,0.1,0.6 metal=0.4 rough=0.35 emit=0.05,0.1,0.2 emit_strength=2 alpha=blend";
    let mut bad = vec![];
    for (what, graph, plain) in [
        ("own values", format!("m {{ base = base+obj*0; metal = metal+obj.x*0; rough = rough+obj.x*0; alpha = alpha+obj.x*0; emit = emit+obj*0 }} {own}"), format!("m {own}")),
        ("strength alone", "m { emit_strength = 2+obj.x*0 } emit=0.05,0.1,0.2 emit_strength=9".into(), "m emit=0.05,0.1,0.2 emit_strength=2".into()),
        ("emission in one branch", "m { if obj.x > 9 { emit = #ff0000 } } base=0.8,0.3,0.1".into(), "m base=0.8,0.3,0.1".into()),
        ("cutoff", "m { alpha = obj.x+0.5 } alpha=mask cutoff=0.3".into(), "m { alpha = obj.x > -0.2 } alpha=mask".into()),
        ("unlit", "m { base = vec(0.8,0.3,0.1)+obj*0 } unlit=true".into(), "m base=0.8,0.3,0.1 unlit=true".into()),
        ("toon", "m { base = vec(0.8,0.3,0.1)+obj*0 } toon=R".into(), "m base=0.8,0.3,0.1 toon=R".into()),
        ("translucent", "m { base = vec(0.8,0.3,0.1)+obj*0 } translucency=0.6".into(), "m base=0.8,0.3,0.1 translucency=0.6".into()),
        ("one file twice", "m { base = image(\"a.bmp\"); rough = 0.5+image(\"a.bmp\", space=data).x*0 }".into(), "m { base = image(\"a.bmp\") } rough=0.5".into()),
    ] {
        let mut shots = vec![];
        for (k, m) in [&graph, &plain].into_iter().enumerate() {
            let l = ss.load(&scene(m), &work).unwrap();
            assert!(l.warn.is_empty(), "{what}: {:?}", l.warn);
            shots.push(ss.render(&[1], engine, 16, &work.join(format!("{engine}{k}"))).unwrap().files[0].clone());
        }
        let code = format!(
            "import numpy as np\ndef px(f):\n    im = D.images.load(f); im.colorspace_settings.name = 'Non-Color'\n    a = np.empty(len(im.pixels), 'f'); im.pixels.foreach_get(a); D.images.remove(im); return a\nRESULT = float(np.abs(px(r'{}') - px(r'{}')).mean() * 255)",
            shots[0].display(),
            shots[1].display()
        );
        let d = ss.run_bpy(&code).unwrap()["result"].as_f64().unwrap();
        eprintln!("{what} {engine}: {d:.3}");
        if d > 0.4 {
            bad.push(format!("{what} {engine}: {d:.3}"));
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    assert!(bad.is_empty(), "{bad:?}");
}
