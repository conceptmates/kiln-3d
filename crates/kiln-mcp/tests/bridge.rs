//! The real `kiln-bridge` backend against Blender (feature `bridge`): warm load, incremental apply,
//! `run` output, crash + restart, clean shutdown. Needs Blender + GPU, so it is ignored by default:
//! `cargo test -p kiln-mcp --features bridge --test bridge -- --ignored`.
#![cfg(feature = "bridge")]
use kiln_bridge::session::{find_blender, SessionCfg};
use kiln_mcp::backend::{BlenderBridge, BlenderReq};
use kiln_mcp::bridge::KilnBridge;
use std::path::Path;

/// One Blender at a time: together they fill a card of 4 GB, and the last ones find no memory.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

const SRC: &str = r#"kiln 1
scene t
timeline fps=24 frames=1..2
render mode=blender res=320x180
world color=0.2,0.2,0.25 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh Box cube size=1 mat=red
obj A mesh=Box pos=0,0,0.5
light Sun sun strength=3 rot=40,0,30
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
"#;

#[test]
#[ignore = "needs Blender + GPU"]
fn warm_session() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kiln-mcp-bridge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    assert!(!b.started());
    let s = kiln_lang::parse(SRC).unwrap();
    let req = |out: &str, inline: bool| BlenderReq {
        engine: kiln_ir::Engine::Eevee,
        standalone: false,
        frames: vec![1],
        res: [320, 180],
        spp: 4,
        out: dir.join(out),
        video: false,
        inline,
        stills: vec![],
        layers: vec![],
    };
    let mut n = 0;
    let d = b
        .render(&s, &dir, &req("a.png", false), &mut |k| n = k)
        .unwrap();
    assert!(dir.join("a.png").is_file() && n == 1);
    assert!(d.note.starts_with("blender-bridge"), "{}", d.note);
    assert!(b.last_sync.contains("load"), "{}", b.last_sync);
    // an edit is applied, not reloaded
    let mut s2 = s.clone();
    s2.objects[0].xf.pos[0] = 0.5;
    let d = b
        .render(&s2, &dir, &req("b.png", true), &mut |_| {})
        .unwrap();
    assert!(b.last_sync.starts_with("apply"), "{}", b.last_sync);
    assert_eq!(&d.jpeg.unwrap()[..2], &[0xFF, 0xD8]);
    // a video: the reply's codec/fps/frame count is read back from the file
    let v = BlenderReq {
        frames: vec![1, 2],
        video: true,
        ..req("c.mp4", false)
    };
    b.render(&s2, &dir, &v, &mut |_| {}).unwrap();
    let i = kiln_mcp::mp4::info(&dir.join("c.mp4")).expect("mp4 info");
    // size and the GPU encoder name are read back too (v7: 7 ffprobe runs for them):
    // NVENC on Linux/NVIDIA, VideoToolbox on macOS
    let enc = if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else {
        "h264_nvenc"
    };
    assert_eq!(
        i.short(),
        format!("h264 320x180 24fps 2f encoder={enc}"),
        "{i:?}"
    );
    // run: print output and RESULT come back
    let t = b
        .run(
            &s2,
            &dir,
            "print('x', round(bpy.data.objects['A'].location.x, 3)); RESULT = 7",
        )
        .unwrap();
    assert!(t.starts_with("x 0.5\nRESULT 7"), "{t}");
    let pid = b.pid().unwrap();
    // a crash is a structured error; the next call restarts Blender
    let e = b.run(&s2, &dir, "import os; os._exit(3)").unwrap_err();
    assert_eq!(e.code, "E_BRIDGE");
    assert!(e.msg.contains("crashed"), "{}", e.msg);
    assert!(!b.started() && b.crashes == 1);
    let t = b.run(&s2, &dir, "print('back')").unwrap();
    assert!(t.starts_with("back"), "{t}");
    let pid2 = b.pid().unwrap();
    assert_ne!(pid, pid2);
    drop(b);
    assert!(
        !Path::new(&format!("/proc/{pid2}")).exists(),
        "Blender quit"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Test scenes root (`KILN_SCENES`: holds `baseline/scenes/<name>`; unset = an empty path, the tests skip).
fn scenes_root() -> std::path::PathBuf {
    std::env::var_os("KILN_SCENES")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
}

/// Pixels darker than 20/255 in the centre of a 240x135 Cycles render of `s` (the product glass
/// sits there), with the light-path limits `bounces` (None = Kiln's default).
fn dark_pixels(
    b: &mut KilnBridge,
    s: &kiln_ir::Scene,
    dir: &Path,
    bounces: Option<[u32; 5]>,
    tag: &str,
) -> usize {
    let mut s = s.clone();
    s.render.bounces = bounces;
    let req = BlenderReq {
        engine: kiln_ir::Engine::Cycles,
        standalone: false,
        frames: vec![s.timeline.start],
        res: [240, 135],
        spp: 128,
        out: dir.join(format!("{tag}.png")),
        video: false,
        inline: false,
        stills: vec![],
        layers: vec![],
    };
    b.render(&s, dir, &req, &mut |_| {}).unwrap();
    let png = std::fs::read(dir.join(format!("{tag}.png"))).unwrap();
    let im = kiln_mcp::preview::decode_png(&png).unwrap();
    let mut n = 0;
    for y in im.h / 4..im.h * 3 / 4 {
        for x in im.w / 3..im.w * 2 / 3 {
            let i = ((y * im.w + x) * 4) as usize;
            let l = (im.rgba[i] as u32 + im.rgba[i + 1] as u32 + im.rgba[i + 2] as u32) / 3;
            n += usize::from(l < 20);
        }
    }
    n
}

/// Agent test v3 product glass (Phase 0 product_pbr, when present): with Blender's default light
/// paths (4 glossy bounces) the thick glass has black holes in Cycles; the glass-safe default
/// (`Scene::bounces`: 16,4,16,16,8 when a material transmits) has none.
#[test]
#[ignore = "needs Blender + GPU"]
fn glass_is_not_black_in_cycles() {
    let src = scenes_root().join("baseline/scenes/product_pbr");
    if find_blender(None).is_err() || !src.join("scene.glb").exists() {
        kiln_skip::skip(format!("no Blender or {} missing (set KILN_SCENES)", src.display()));
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kiln-mcp-glass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["scene.glb", "extras.json"] {
        std::fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    let extras = std::fs::read_to_string(dir.join("extras.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        extras,
        base: Some(dir.clone()),
        name: None,
    };
    let mut s = kiln_io::import::import_gltf(&dir.join("scene.glb"), &opts)
        .unwrap()
        .scene;
    // the agent's 120 mm close-up of the glass
    for o in &mut s.objects {
        if let kiln_ir::ObjKind::Camera(c) = &mut o.kind {
            c.lens = 120.0;
        }
    }
    assert_eq!(s.bounces(), [16, 4, 16, 16, 8]);
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    let old = dark_pixels(&mut b, &s, &dir, Some([12, 4, 4, 12, 8]), "blender");
    let new = dark_pixels(&mut b, &s, &dir, None, "kiln");
    eprintln!("glass black pixels: blender-default {old} glass-safe {new}");
    assert!(
        old >= 20,
        "Blender's limits no longer blacken the glass: {old}"
    );
    assert!(new <= 2, "glass-safe default still has black holes: {new}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `run` changes live in the warm session until the next render, which reloads the scene from
/// the IR (agent test v3 product: leftovers were taken for Kiln bugs). The first changing snippet
/// says so; a read-only one does not.
#[test]
#[ignore = "needs Blender"]
fn run_changes_reset_at_next_render() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kiln-mcp-runreset-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    let s = kiln_lang::parse(SRC).unwrap();
    let read = "print(round(bpy.data.objects['A'].location.x, 2))";
    let t = b.run(&s, &dir, read).unwrap();
    assert!(t.starts_with("0.0\n") && !t.contains("note:"), "{t}");
    let t = b
        .run(&s, &dir, "bpy.data.objects['A'].location.x = 9")
        .unwrap();
    assert!(t.contains("note: bpy changes stay"), "{t}");
    // later runs see it, without repeating the note
    let t = b.run(&s, &dir, read).unwrap();
    assert!(t.starts_with("9.0\n") && !t.contains("note:"), "{t}");
    let req = BlenderReq {
        engine: kiln_ir::Engine::Eevee,
        standalone: false,
        frames: vec![1],
        res: [64, 36],
        spp: 1,
        out: dir.join("a.png"),
        video: false,
        inline: false,
        stills: vec![],
        layers: vec![],
    };
    b.render(&s, &dir, &req, &mut |_| {}).unwrap();
    assert!(b.last_sync.contains("(after run)"), "{}", b.last_sync);
    let t = b.run(&s, &dir, read).unwrap();
    assert!(t.starts_with("0.0\n"), "IR position not restored: {t}");
    let _ = std::fs::remove_dir_all(&dir);
}

const CHROME: &str = r#"kiln 1
scene m
timeline fps=24 frames=1..1
render mode=blender res=96x96 view=Standard
world color=0.012,0.015,0.035 strength=1 REFLECT
mat chrome base=0.9,0.9,0.95 metal=1 rough=0.2
mesh Box cube size=1 mat=chrome
obj Box mesh=Box rot=30,0,45
cam Cam lens=50 pos=0,-4,0 rot=90,0,0
"#;

/// Agent test v3 motion: polished metal in a dark plain world mirrors black (the "silver" prism
/// read as a dark outline). The auto `world reflect` gradient makes it read; `reflect=0` is
/// Blender's plain world. Mean luma of the cube's centre, EEVEE.
#[test]
#[ignore = "needs Blender + GPU"]
fn polished_metal_reads_in_a_dark_world() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kiln-mcp-chrome-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    let mut luma = |reflect: &str, tag: &str| {
        let s = kiln_lang::parse(&CHROME.replace("REFLECT", reflect)).unwrap();
        let req = BlenderReq {
            engine: kiln_ir::Engine::Eevee,
            standalone: false,
            frames: vec![1],
            res: [96, 96],
            spp: 16,
            out: dir.join(format!("{tag}.png")),
            video: false,
            inline: false,
            stills: vec![],
            layers: vec![],
        };
        b.render(&s, &dir, &req, &mut |_| {}).unwrap();
        let im = kiln_mcp::preview::decode_png(&std::fs::read(&req.out).unwrap()).unwrap();
        let mut sum = 0u32;
        for y in 44..53 {
            for x in 44..53 {
                let i = ((y * im.w + x) * 4) as usize;
                sum += (im.rgba[i] as u32 + im.rgba[i + 1] as u32 + im.rgba[i + 2] as u32) / 3;
            }
        }
        sum / 81
    };
    let off = luma("reflect=0", "off");
    let auto = luma("", "auto");
    eprintln!("chrome centre luma: reflect=0 {off}, auto {auto}");
    assert!(auto >= 60 && auto >= off + 40, "{off} -> {auto}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Agent test v3: `key` tracks (pos, vis) and a moved `add part=` reach Blender. The part's
/// `pos=` used to be cancelled by the adopt correction (part GLB nodes are all named `body`).
#[test]
#[ignore = "needs Blender"]
fn keys_and_part_moves_reach_blender() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kiln-mcp-keys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    let src = format!(
        "{SRC}clip keys\ntrack keys A.pos linear 1:0,0,0.5 2:0,0,2\ntrack keys A.vis step 1:1 2:0\n"
    );
    let mut s = kiln_lang::parse(&src).unwrap();
    let t = kiln_mcp::text::tokens("add part=plane name=Card at=1,0,0");
    let kv = kiln_mcp::parts::words(&t[1..], 1).unwrap();
    kiln_mcp::parts::add(&mut s, &dir, &kv).unwrap();
    let card = s.find(kiln_ir::Kind::Object, "Card").unwrap();
    s.objects.iter_mut().find(|o| o.id == card).unwrap().xf.pos = [2.0, 0.5, 1.0];
    let code = "sc=bpy.context.scene\nfor f in (1, 2):\n    sc.frame_set(f)\n    a=bpy.data.objects['A']\n    print(f, round(a.matrix_world.translation.z, 2), a.hide_render)\nprint('card', [round(v, 2) for v in bpy.data.objects['Card'].matrix_world.translation])";
    let t = b.run(&s, &dir, code).unwrap();
    assert!(t.contains("1 0.5 False\n2 2.0 True"), "{t}");
    assert!(t.contains("card [2.0, 0.5, 1.0]"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `engine=kiln-cycles` fails by name when the standalone build is missing or lacks something;
/// it never falls back to Blender (which would start here).
#[test]
fn standalone_never_falls_back() {
    let dir = std::env::temp_dir().join(format!("kiln-mcp-standalone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    let dust = "particles Dust pos=0,0,1 from=box area=1,1,1 burst=0:20 life=1\n";
    for src in [
        SRC.replace("render ", "render look=Punchy "),
        format!("{SRC}{dust}"),
    ] {
        let s = kiln_lang::parse(&src).unwrap();
        let req = BlenderReq {
            engine: kiln_ir::Engine::Cycles,
            standalone: true,
            frames: vec![1],
            res: [64, 36],
            spp: 1,
            out: dir.join("k.png"),
            video: false,
            inline: false,
            stills: vec![],
            layers: vec![],
        };
        let e = b.render(&s, &dir, &req, &mut |_| {}).unwrap_err();
        assert!(["E_NO_CYCLES", "E_UNSUPPORTED"].contains(&e.code), "{e:?}");
        assert!(e.hint.contains("Blender Cycles") && !b.started(), "{e:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// With `KILN_CYCLES` set, `engine=cycles` still renders in Blender; only `kiln-cycles` runs the
/// standalone build. Both run the scene's code and physics first.
#[test]
#[ignore = "needs Blender + GPU"]
fn cycles_is_blender_unless_named() {
    let Some(k) = std::env::var_os("KILN_CYCLES") else {
        kiln_skip::skip("KILN_CYCLES unset");
        return;
    };
    if find_blender(None).is_err() || !Path::new(&k).is_file() {
        kiln_skip::skip("no Blender or no standalone Cycles");
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("kiln-mcp-engines-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut b = KilnBridge::new(SessionCfg {
        work: dir.join("work"),
        ..SessionCfg::default()
    });
    let made = "code Row {\n  for i in 0..3 { sphere(r=0.3, pos=[i - 1, -1, 1], mat=red) }\n}\n";
    let s = kiln_lang::parse(&format!("{SRC}body A active\n{made}")).unwrap();
    for (standalone, label) in [(false, "blender-bridge"), (true, "cycles-standalone")] {
        let req = BlenderReq {
            engine: kiln_ir::Engine::Cycles,
            standalone,
            frames: vec![1],
            res: [160, 90],
            spp: 4,
            out: dir.join(format!("{label}.png")),
            video: false,
            inline: false,
            stills: vec![],
            layers: vec![],
        };
        let d = b.render(&s, &dir, &req, &mut |_| {}).unwrap();
        assert!(d.note.starts_with(label), "{}", d.note);
        assert!(req.out.is_file());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
