//! Material graphs on the GPU: same picture as the plain material, finite output from bad maths, alpha cut-outs with
//! their shadows, and a frame that depends on its number only. Needs a Vulkan ray-query or Metal GPU; skips without one
//! unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, RenderRequest, Session};

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

/// A panel facing the camera with a floor under it, lit by a sun from the front left above.
fn scene(mat: &str) -> kiln_ir::Scene {
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..23\nworld color=0.4,0.4,0.4\n{mat}\nmat floor base=0.6,0.6,0.6 rough=1\n\
         mesh p cube size=1 mat=m\nmesh f cube size=1 mat=floor\nobj P mesh=p pos=0,0,0.5 scale=1,0.05,1\n\
         obj F mesh=f pos=0,0,-0.05 scale=6,6,0.1\ncam Cam lens=35 pos=0,-3,1.4 rot=72,0,0\nlight Key sun strength=3 rot=50,0,-30\n"
    );
    kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"))
}

const R: u32 = 192;
fn fast() -> RenderRequest {
    RenderRequest::fast(R, R)
}
fn pt() -> RenderRequest {
    RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(R, R, 16) }
}

/// `KILN_TEST_MODE=fast` leaves the path tracer out: its graph kernels take minutes to compile on a new driver.
fn modes() -> Vec<RenderRequest> {
    if std::env::var("KILN_TEST_MODE").is_ok_and(|v| v == "fast") {
        kiln_skip::skip("only fast mode: KILN_TEST_MODE=fast");
        return vec![fast()];
    }
    vec![fast(), pt()]
}

fn shot(s: &mut Session, mat: &str, frame: i64, req: &RenderRequest) -> Vec<u8> {
    let id = s.load(&scene(mat), &mut Assets::new(".")).expect("load");
    let f = s.render_frame(frame, req).unwrap_or_else(|e| panic!("{e:?}: {mat}")).rgba;
    s.unload(id).expect("unload");
    f
}

/// Mean absolute difference, 0..255.
fn diff(a: &[u8], b: &[u8]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.len() as f64
}
fn px(a: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * R + x) * 4) as usize;
    [a[i], a[i + 1], a[i + 2]]
}

#[test]
fn constant_graph_is_the_plain_material() {
    let Some(mut s) = session() else { return };
    for req in modes() {
        let a = shot(&mut s, "mat m base=0.8,0.2,0.1 rough=0.4 metal=0.3", 0, &req);
        let b = shot(&mut s, "mat m { base = vec(0.8,0.2,0.1)+obj*0; rough = 0.4+obj.x*0; metal = 0.3+obj.x*0 }", 0, &req);
        assert!(diff(&a, &b) < 0.05, "{:?}: {}", req.mode, diff(&a, &b));
        if req.mode != pt().mode {
            continue; // round highlights only there, as EEVEE has them (kiln patch k38)
        }
        // the long highlight of brushed metal: the path tracer lost a graph's (kiln patch k162)
        let ball = "rough=0.4 metal=1\nmesh b sphere r=0.4 seg=48 rings=24 mat=m\nobj Ball mesh=b pos=0,-0.7,0.6\n";
        let [round, a, b] = [("", ""), ("aniso=0.8", ""), ("", "{ aniso = 0.8+obj.x*0 }")]
            .map(|(plain, graph)| shot(&mut s, &format!("mat m {graph} base=0.8,0.7,0.6 {plain} {ball}"), 0, &req));
        assert!(diff(&a, &round) > 0.3, "{:?}: no long highlight, {}", req.mode, diff(&a, &round));
        assert!(diff(&a, &b) < 0.05, "{:?}: {}", req.mode, diff(&a, &b));
    }
}

/// `obj` is in metres: stretching a thing, or what it hangs on, does not stretch a pattern in it. Here nothing is turned, so
/// it is the place in the world from the object's origin; and a small mesh made large looks like a large one, copies too.
#[test]
fn obj_is_in_metres_whatever_the_scale() {
    let Some(mut s) = session() else { return };
    let egg = "mesh b sphere r=1 seg=48 rings=24 mat=m\nobj Up pos=0,-0.6,0.8 scale=0.5,0.5,0.25\nobj Egg mesh=b parent=Up scale=0.6,0.4,1\n";
    let own = format!("mat m {{ base = noise(obj, 9).color*(0.6+0.4*obj_nrm); bump = noise(obj, 14)*0.02 }} rough=0.8\n{egg}");
    let world = own.replace("obj_nrm", "nrm").replace("noise(obj,", "noise(pos-obj_loc,");
    let copies = |size: f32, scale: f32| {
        format!(
            "mat m {{ base = noise(obj, 9).color }}\nmesh c cube size={size} mat=m\nobj Up pos=0.8,0,1.4 rot=0,30,0 scale=1,2,1\n\
             obj A mesh=c parent=Up scale={scale},{scale},{scale}\n\
             particles Bits pos=-0.3,-0.4,0.3 from=box area=0.8,0.4,0.6 rate=30 warm=1 life=1 vel=0,0,0.2 draw=inst inst=A size=0.8 seed=5\n"
        )
    };
    for req in modes() {
        let [a, b, plain] = [&own, &world, &format!("mat m base=0.5,0.5,0.5\n{egg}")].map(|m| shot(&mut s, m, 0, &req));
        assert!(diff(&a, &plain) > 2.0, "{:?}: no pattern, {}", req.mode, diff(&a, &plain));
        assert!(diff(&a, &b) < 0.3, "{:?}: {}", req.mode, diff(&a, &b));
        let [a, b] = [(1.0, 0.3), (3.0, 0.1)].map(|(m, o)| shot(&mut s, &copies(m, o), 6, &req));
        assert!(diff(&a, &b) < 0.3, "{:?}: copies {}", req.mode, diff(&a, &b));
    }
}

/// Fisheye, panorama, parallel rays and a lens of one's own (kiln patch k93): the graph kernels make the same camera rays
/// as the kernels that shade. The graph splits the panel at its middle, so a wrong ray shows as well as a missing one.
#[test]
fn every_camera_sees_graphs() {
    let Some(mut s) = session() else { return };
    let mut shot = |mat: &str, cam: &str, req: &RenderRequest| {
        let mut sc = kiln_lang::print(&scene(mat));
        let at = sc.find("cam Cam").expect("camera");
        let end = at + sc[at..].find('\n').expect("line end");
        sc.replace_range(at..end, &format!("cam Cam {cam} pos=0,-1.2,0.5 rot=90,0,0"));
        let sc = kiln_lang::parse(&sc).unwrap_or_else(|e| panic!("{e:?}\n{sc}"));
        let id = s.load(&sc, &mut Assets::new(".")).expect("load");
        let f = s.render_frame(0, req).expect("render").rgba;
        s.unload(id).expect("unload");
        f
    };
    let graph = "mat m { emit = (obj.x > 0) ? #f00 : #00f; base = #000 } spec=0";
    for req in modes() {
        for cam in ["lens=35", "ortho=1.5", "pano=fisheye fov=150", "pano=equirect", "ray=\"dir = vec3(x, y + 0.2*sin(3*x), -1.5)\""] {
            let f = shot(graph, cam, &req);
            let (l, r) = (px(&f, R / 2 - 6, R / 2), px(&f, R / 2 + 6, R / 2));
            assert!(l[2] > 150 && l[0] < 90 && r[0] > 150 && r[2] < 90, "{:?} {cam}: {l:?} {r:?}", req.mode);
            let (a, b) = (shot("mat m base=0.8,0.2,0.1 rough=0.4", cam, &req), shot("mat m { base = vec(0.8,0.2,0.1)+obj*0; rough = 0.4 }", cam, &req));
            assert!(diff(&a, &b) < 0.05, "{:?} {cam}: {}", req.mode, diff(&a, &b));
        }
    }
}

#[test]
fn bad_maths_stays_finite_and_the_gpu_answers() {
    let Some(mut s) = session() else { return };
    for req in modes() {
        let bad = "mat m { z = obj.x*0; base = vec(1/z, log(z-1), sqrt(z-1)); rough = z/z; metal = pow(z-2, 0.5); bump = 1/z; emit = noise(obj/z, 1/z, detail=15) }";
        let f = shot(&mut s, bad, 0, &req);
        // the floor around the panel is what it is with a plain panel: no NaN spread through bounces or history
        let g = shot(&mut s, "mat m base=0,0,0", 0, &req);
        let (a, b) = (px(&f, R / 2, R - 4), px(&g, R / 2, R - 4));
        assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 90) && a.iter().any(|v| *v > 8), "{:?}: {a:?} {b:?}", req.mode);
    }
}

#[test]
fn alpha_cuts_holes_in_the_panel_and_its_shadow() {
    let Some(mut s) = session() else { return };
    for req in modes() {
        let solid = shot(&mut s, "mat m base=0.8,0.1,0.1", 0, &req);
        let none = shot(&mut s, "mat m { alpha = step_(obj.x) } base=0.8,0.1,0.1 alpha=mask".replace("step_(obj.x)", "obj.x*0").as_str(), 0, &req);
        let half = shot(&mut s, "mat m { alpha = obj.x > 0 } base=0.8,0.1,0.1 alpha=mask", 0, &req);
        let again = shot(&mut s, "mat m { alpha = obj.x > 0 } base=0.8,0.1,0.1 alpha=mask", 0, &req);
        assert!(half == again, "{:?}: other pixels when the same picture is drawn again (k144, k182)", req.mode);
        // left half open (background shows), right half solid
        let (l, r, y) = (R / 2 - R / 8, R / 2 + R / 8, R / 2);
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 40);
        assert!(near(px(&half, r, y), px(&solid, r, y)), "{:?} right {:?} {:?}", req.mode, px(&half, r, y), px(&solid, r, y));
        assert!(near(px(&half, l, y), px(&none, l, y)), "{:?} left {:?} {:?}", req.mode, px(&half, l, y), px(&none, l, y));
        assert!(!near(px(&half, l, y), px(&solid, l, y)), "{:?}", req.mode);
        // the whole-panel hole leaves no shadow: some floor pixel is brighter than under the solid panel
        let floor = |c: [u8; 3]| c[0].abs_diff(c[1]) < 12;
        let lit = (0..R).any(|x| (R / 3..R).any(|y| floor(px(&solid, x, y)) && px(&none, x, y)[1] > px(&solid, x, y)[1].saturating_add(30)));
        assert!(lit, "{:?}: shadow stays", req.mode);
    }
}

/// Fast mode hands graph results from small kernels to the big one (kiln patch m03): a graph of constants must look like
/// the same constants written on the line, straight, through glass, in a mirror and as a cut-out that cuts nothing.
#[test]
fn fast_mode_shows_graphs_through_glass_and_in_mirrors() {
    let Some(mut s) = session() else { return };
    let text = |m: &str| {
        let t = format!(
            "kiln 1\nscene t\ntimeline fps=24 frames=0..23\nworld color=0.4,0.4,0.4\n{m}\nmat glass base=1,1,1 transmission=1 rough=0 ior=1.45\n\
             mat mirror base=0.9,0.9,0.9 metal=1 rough=0.02\nmesh p cube size=1 mat=m\nmesh g sphere r=0.4 seg=48 rings=24 mat=glass\n\
             mesh r sphere r=0.4 seg=48 rings=24 mat=mirror\nobj P mesh=p pos=0,0.8,0.5 scale=3,0.05,1.4\nobj F mesh=p pos=0,0,-0.45 scale=5,5,0.1\n\
             obj G mesh=g pos=-0.5,-0.4,0.1\nobj R mesh=r pos=0.5,-0.4,0.1\ncam Cam lens=35 pos=0,-3,0.8 rot=80,0,0\n\
             light Key sun strength=3 rot=50,0,-30\n"
        );
        kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"))
    };
    let mut shot = |m: &str| {
        let id = s.load(&text(m), &mut Assets::new(".")).expect("load");
        let f = s.render_frame(0, &fast()).expect("render").rgba;
        s.unload(id).expect("unload");
        f
    };
    let line = shot("mat m base=0.7,0.2,0.1 rough=0.4 clearcoat=0.5");
    let graph = shot("mat m { base = rgb(0.7,0.2,0.1); rough = 0.4 } clearcoat=0.5");
    assert!(diff(&line, &graph) < 0.15, "graph {}", diff(&line, &graph));
    let line = shot("mat m base=0.7,0.2,0.1 rough=0.4 alpha=mask cutoff=0.5");
    let graph = shot("mat m { base = rgb(0.7,0.2,0.1); rough = 0.4; alpha = 1 } alpha=mask cutoff=0.5");
    assert!(diff(&line, &graph) < 0.15, "graph with alpha {}", diff(&line, &graph));
}

#[test]
fn a_frame_alone_equals_the_frame_in_sequence() {
    let Some(mut s) = session() else { return };
    let m = "mat m { base = noise(obj+vec(0,0,time), 4).color; emit = #f40*(0.5+0.5*sin(time*9)); bump = noise(obj, 9, w=time)*0.02 }";
    if modes().len() == 2 {
        let alone = shot(&mut s, m, 12, &pt());
        let first = shot(&mut s, m, 0, &pt());
        let id = s.load(&scene(m), &mut Assets::new(".")).expect("load");
        let mut last = vec![];
        for f in 0..=12 {
            last = s.render_frame(f, &pt()).expect("render").rgba;
        }
        assert_eq!(diff(&alone, &last), 0.0, "pt frame 12 alone and after 0..11");
        assert!(diff(&alone, &first) > 2.0, "time moves the material");
        s.unload(id).expect("unload");
    }
    let id = s.load(&scene(m), &mut Assets::new(".")).expect("load");
    s.render_frame(5, &fast()).expect("render");
    s.reset_history();
    let b = s.render_frame(12, &fast()).expect("render").rgba;
    s.unload(id).expect("unload");
    let a = shot(&mut s, m, 12, &fast());
    assert!(diff(&a, &b) < 0.05, "fast frame 12 alone and after a cut: {}", diff(&a, &b));
}

/// A graph that sets nothing new must be the plain material: the values it reads are the keys on the line times their
/// textures and the mesh's colours, and emission without its strength.
#[test]
fn a_graph_reads_the_materials_own_values() {
    let Some(mut s) = session() else { return };
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("own_values");
    std::fs::create_dir_all(&dir).unwrap();
    let image = |name: &str, c: &dyn Fn(u8, u8) -> [u8; 4]| {
        let px: Vec<u8> = (0..8).flat_map(|y| (0..8).flat_map(move |x| c(x, y))).collect();
        let mut w = Vec::new();
        image_webp::WebPEncoder::new(&mut w).encode(&px, 8, 8, image_webp::ColorType::Rgba8).unwrap();
        std::fs::write(dir.join(name), w).unwrap();
    };
    image("base.webp", &|x, y| [60 + 25 * x, 230 - 25 * y, 120, 90 + 20 * x]);
    image("mr.webp", &|x, y| [0, 40 + 25 * y, if x < 4 { 20 } else { 230 }, 255]);
    image("emit.webp", &|x, y| [20 * x, 90, 25 * y, 255]);
    image("normal.webp", &|x, y| [100 + 8 * x, 160 - 8 * y, 240, 255]);
    let maps = "base_tex=\"base.webp\" mr_tex=\"mr.webp\" emit_tex=\"emit.webp\"";
    // the same pictures read by the graph, from where the line has them: repeated, turned, moved
    let laid: String = ["base", "mr", "emit", "normal"].map(|k| format!("{k}_tex=\"{k}.webp\" {k}_tex_xf=0.2,0.1,30,2,3 ")).concat();
    let mut shot = |mat: &str, req: &RenderRequest| {
        let id = s.load(&scene(mat), &mut Assets::new(&dir)).unwrap_or_else(|e| panic!("{mat}: {e}"));
        let f = s.render_frame(0, req).expect("render").rgba;
        s.unload(id).expect("unload");
        f
    };
    let glow = "emissive=0.5,0.3,0.1 emit_strength=1.5";
    for req in modes() {
        // (graph, its keys, the plain material with the same look)
        for (graph, keys, plain) in [
            ("base = base*1", "base=0.8,0.2,0.1".to_string(), "base=0.8,0.2,0.1".to_string()),
            ("base = base*0.5; rough = rough+0.1; metal = metal*0.5", "base=0.8,0.2,0.1 rough=0.2 metal=0.8".into(), "base=0.4,0.1,0.05 rough=0.3 metal=0.4".into()),
            ("if obj.x > 9 { base = #333 }", "base=0.8,0.2,0.1".into(), "base=0.8,0.2,0.1".into()),
            ("emit = vec3(alpha); base = #000", "base=1,1,1,0.4 spec=0".into(), "base=0,0,0 emissive=0.4,0.4,0.4 spec=0".into()),
            ("emit = emit*0.5", "emissive=0.5,0.3,0.1 emit_strength=3".into(), "emissive=0.25,0.15,0.05 emit_strength=3".into()),
            ("emit = emit; emit_strength = 2", "emissive=0.2,0.1,0.05 emit_strength=5".into(), "emissive=0.2,0.1,0.05 emit_strength=2".into()),
            ("emit_strength = 2+obj.x*0", "emissive=0.2,0.1,0.05".into(), "emissive=0.2,0.1,0.05 emit_strength=2".into()),
            ("emit_strength = 3", "base=0.5,0.5,0.5".into(), "base=0.5,0.5,0.5".into()),
            ("if obj.x > 9 { emit = #f40 }", "base=0.5,0.5,0.5".into(), "base=0.5,0.5,0.5".into()),
            ("rough = rough+emit.x*0", glow.into(), glow.into()),
            ("base = base*1; metal = metal*1; rough = rough*1; emit = emit*1", format!("{maps} {glow} base=0.9,0.8,0.7"), format!("{maps} {glow} base=0.9,0.8,0.7")),
            (
                "base = image(base_tex).color; m = image(mr_tex, tex_uv).color; rough = m.y; metal = m.z; emit = image(emit_tex).color
                 normal = normalmap(image(normal_tex).color)",
                format!("{laid} {glow} base=0.9,0.8,0.7 rough=0.8 metal=0.9 normal_scale=0.7"),
                format!("{laid} {glow} base=0.9,0.8,0.7 rough=0.8 metal=0.9 normal_scale=0.7"),
            ),
            ("base = base*1; alpha = alpha*1", format!("{maps} base=0.9,0.8,0.7 alpha=mask cutoff=0.6"), format!("{maps} base=0.9,0.8,0.7 alpha=mask cutoff=0.6")),
            ("emit_strength = 2", format!("{maps} emissive=1,1,1 base=0,0,0"), format!("{maps} emissive=1,1,1 base=0,0,0 emit_strength=2")),
        ] {
            let (a, b) = (shot(&format!("mat m {{ {graph} }} {keys}"), &req), shot(&format!("mat m {plain}"), &req));
            // past the first bounces the path tracer reads the nearest texel of a plain material's pictures (upstream)
            assert!(diff(&a, &b) < 0.15, "{:?} {{ {graph} }} {keys}: {}", req.mode, diff(&a, &b));
        }
    }
}

/// From a colour picture read in the alpha test a driver made code that never ends (kiln patch m21), and the card was lost.
/// So a second process draws these and is stopped when one takes too long: a red test, and the others keep their card. Its
/// clock starts once the kernels are ready, after a cut-out graph without a picture.
#[test]
fn a_colour_picture_in_the_alpha_test_ends() {
    use std::{io::BufRead, process::Stdio, sync::mpsc, time::Duration};
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("alpha_picture");
    if std::env::var_os("KILN_TEST_CHILD").is_some() {
        let Some(mut s) = session() else { return };
        for req in modes() {
            for mat in [
                "mat m { alpha = obj.x > 0 } alpha=mask",
                "mat m { alpha = image(\"c.webp\").color.x } alpha=mask cutoff=0.2",
                "mat m { base = base*1; alpha = alpha*1 } base_tex=\"c.webp\" alpha=mask",
                "mat m { base = base*1; alpha = alpha*1 } emit_tex=\"c.webp\" emissive=1,1,1 alpha=mask",
            ] {
                let id = s.load(&scene(mat), &mut Assets::new(&dir)).unwrap_or_else(|e| panic!("{mat}: {e}"));
                s.render_frame(0, &req).unwrap_or_else(|e| panic!("{:?} {mat}: {e}", req.mode));
                s.unload(id).expect("unload");
                println!("\ndrawn {:?} {mat}", req.mode);
            }
        }
        return;
    }
    if session().is_none() {
        return;
    }
    std::fs::create_dir_all(&dir).unwrap();
    let px: Vec<u8> = (0..64u8).flat_map(|i| [60 + 25 * (i % 8), 230 - 25 * (i / 8), 120, 90 + 20 * (i % 8)]).collect();
    let mut w = Vec::new();
    image_webp::WebPEncoder::new(&mut w).encode(&px, 8, 8, image_webp::ColorType::Rgba8).unwrap();
    std::fs::write(dir.join("c.webp"), w).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_colour_picture_in_the_alpha_test_ends", "--nocapture", "--test-threads=1"])
        .env("KILN_TEST_CHILD", "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = std::io::BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || out.lines().map_while(Result::ok).filter(|l| l.starts_with("drawn ")).all(|l| tx.send(l).is_ok()));
    let mut last = String::new();
    for i in 0..4 * modes().len() {
        // the first of each mode waits for the driver to compile
        match rx.recv_timeout(Duration::from_secs(if i % 4 == 0 { 3600 } else { 20 })) {
            Ok(l) => last = l,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("no picture after \"{last}\": {}", if e == mpsc::RecvTimeoutError::Timeout { "the card took more than 20 s" } else { "the process ended" });
            }
        }
    }
    assert!(child.wait().unwrap().success());
}

/// The mesh's colours belong to the base colour a graph reads.
#[test]
fn a_graph_reads_the_meshs_colours() {
    let Some(mut s) = session() else { return };
    let mut shot = |mat: &str, req: &RenderRequest| {
        let t = format!(
            "kiln 1\nscene t\ntimeline fps=24 frames=0..0\nworld color=0.8,0.8,0.8\n{mat}\ncode K {{\n  m = grid(2, 4, 4); c = []\n  \
             for v in m.verts {{ c.push([v.x/2 + 0.5, v.y/2 + 0.5, 0.1]) }}\n  obj(S, mesh={{verts=m.verts, faces=m.faces, colors=c}}, mat=M)\n}}\n\
             cam Cam ortho=2 pos=0,0,3 rot=0,0,0\n"
        );
        let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(".")).expect("load");
        let f = s.render_frame(0, req).expect("render").rgba;
        s.unload(id).expect("unload");
        f
    };
    for req in modes() {
        let (plain, graph) = (shot("mat M rough=1 vcol=true base=0.9,0.9,0.9", &req), shot("mat M { base = base*1 } rough=1 vcol=true base=0.9,0.9,0.9", &req));
        assert!(px(&plain, R / 4, R / 2)[0].abs_diff(px(&plain, 3 * R / 4, R / 2)[0]) > 40, "no colours");
        assert!(diff(&plain, &graph) < 0.1, "{:?}: {}", req.mode, diff(&plain, &graph));
    }
}

/// Every texture in the kernels that render. Drivers compile the interpreter anew in each: smooth Voronoi ran in the
/// test kernel and never ended in the one for surfaces (NVIDIA 595).
#[test]
fn particles_with_a_graph_look_like_the_plain_material() {
    let Some(mut s) = session() else { return };
    let plain = "mat m base=0.8,0.5,0.2,0.7 rough=0.6 alpha=blend emissive=0.1,0.1,0.1\nmat a base=0.8,0.5,0.2 rough=0.6\n";
    let graph = "mat m { base = vec(0.8,0.5,0.2)+obj*0; alpha = 0.7+obj.x*0; emit = vec(0.1)+obj*0 } rough=0.6 alpha=blend\n\
                 mat a { base = vec(0.8,0.5,0.2)+gen*0; rough = 0.6+rand*0 }\n";
    // cards that take colour and opacity, and copies of an object that is not the first in the scene; no lamps: with
    // cut-outs by graph they get a shadow ray each instead of one for all
    let rest = "mesh c cube size=1 mat=a\nobj A mesh=c pos=0.8,0,1.6 scale=0.2,0.2,0.2\n\
                particles Dust pos=-0.5,0,0.3 from=box area=0.8,0.4,0.6 rate=60 warm=1 life=1 vel=0,0,0.2 draw=card size=0.25 mat=m color=#ff8080,#80ff80 opacity=0.8 glow=1 lights=0 seed=3\n\
                particles Bits pos=0.5,0,0.3 from=box area=0.8,0.4,0.6 rate=30 warm=1 life=1 vel=0,0,0.2 draw=inst inst=A size=0.5 color=#ff8080,#8080ff seed=5\n";
    for req in modes() {
        let [a, b, none] = [(plain, rest), (graph, rest), (plain, "")].map(|(m, r)| shot(&mut s, &format!("{m}{r}"), 6, &req));
        assert!(diff(&a, &none) > 2.0, "{:?}: no particles, {}", req.mode, diff(&a, &none));
        assert!(diff(&a, &b) < 0.1, "{:?}: {}", req.mode, diff(&a, &b));
    }
}

#[test]
fn every_texture_ends_in_the_kernels_that_render() {
    let Some(mut s) = session() else { return };
    for req in [RenderRequest::fast(64, 64), RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(64, 64, 1) }] {
        for tex in ["noise(obj, 3", "noise(obj, 3, type=hybrid", "noise(obj, 3, type=ridged", "voronoi(obj, 3", "voronoi(obj, 3, feature=f2", "voronoi(obj, 3, feature=smooth", "voronoi(obj, 3, feature=edge", "voronoi(obj, 3, feature=radius"] {
            for detail in ["0", "1.4", "3"] {
                shot(&mut s, &format!("mat m {{ t = {tex}, detail={detail}); base = t.color; bump = t*0.01 }}"), 0, &req);
            }
        }
    }
}

/// Every loop of the textures through every kernel that runs graphs, against a clock, each texture alone and all in one graph.
/// NVIDIA's compiler (driver 595) made code without an end of these loops five times, each time after a change elsewhere: the card
/// stops for everybody, and the driver takes the device away after seconds or never.
#[test]
fn textures_end_in_every_kernel_in_time() {
    if session().is_none() {
        return;
    }
    let one = ["voronoi(obj, 3", "voronoi(obj, 3, feature=f2", "voronoi(obj, 3, feature=smooth", "voronoi(obj, 3, feature=edge", "voronoi(obj, 3, feature=radius", "noise(obj, 3, distort=1", "noise(obj, 3, type=ridged", "noise(obj, 3, type=hybrid", "wave(obj, 3, distort=2"];
    let graph = |all: &[&str]| {
        let t: String = all.iter().enumerate().map(|(i, t)| format!("t{i} = {t}, detail=1.4); ")).collect();
        let sum: Vec<String> = (0..all.len()).map(|i| format!("vec3(t{i})")).collect();
        format!("{t}t = t0; base = ({})/{}", sum.join("+"), all.len())
    };
    let graphs: Vec<(&str, String)> = one.iter().map(|t| (*t, graph(&[*t]))).chain([("all in one", graph(&one[..7]))]).collect();
    let (say, heard) = std::sync::mpsc::channel();
    let work = std::thread::spawn(move || {
        let mut s = session().expect("there was one just now");
        let mirror = "mat mir base=0.9,0.9,0.9 metal=1 rough=0.02\nmesh back cube size=1 mat=mir\nobj Back mesh=back pos=0,0.7,0.6 rot=0,0,20 scale=2,0.05,1.2";
        // opaque; holes; a see-through material with a graph for its colour; one with a graph for its alpha too
        for (out, own) in [("bump = t*0.01", ""), ("alpha = t > 0.3", "alpha=mask"), ("rough = 0.5", "base=0.8,0.8,0.8,0.5 alpha=blend"), ("alpha = 0.3 + 0.5*t", "alpha=blend")] {
            for (name, graph) in &graphs {
                let mat = format!("mat m {{ {graph}; {out} }} {own}\n{mirror}");
                for req in [RenderRequest::fast(64, 64), RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(64, 64, 1) }] {
                    say.send(format!("{name} {own} {:?}", req.mode)).expect("the test listens");
                    shot(&mut s, &mat, 0, &req);
                }
            }
        }
    });
    let (mut now, mut since) = (String::new(), std::time::Instant::now());
    loop {
        match heard.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(next) => {
                println!("{next}");
                (now, since) = (next, std::time::Instant::now());
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            // what the driver needs to compile a kernel does not count
            Err(_) if kiln_render::preparing().is_some() => since = std::time::Instant::now(),
            Err(_) => assert!(since.elapsed().as_secs() < 30, "no picture after 30 s: {now}"),
        }
    }
    assert!(work.join().is_ok(), "stopped at {now}");
}

/// Programs that try to break the interpreter, one small dispatch each: it must answer, quickly, with finite numbers.
#[test]
fn hostile_graphs_answer_with_finite_values() {
    let Some(_) = session() else { return };
    let ctx = jolteon_gpu::GpuContext::new().expect("gpu");
    // q and i would be NaN and infinity; each step already turns those into 0
    let with = |e: String| {
        let has = |n: &str| e.split(|c: char| !c.is_alphanumeric()).any(|w| w == n);
        let q = if has("q") { "q = z/z + log(z-1) + sqrt(z-1); " } else { "" };
        let i = if has("i") { "i = 1/z*1e30*1e30; " } else { "" };
        format!("z = obj.x*0; {q}{i}base = {e} + z")
    };
    let mut cases: Vec<(String, String)> = vec![];
    for tex in ["noise(obj, 3", "noise(obj, 3, w=q", "noise(obj, 3, type=hybrid", "noise(obj, 3, type=ridged", "voronoi(obj, 3", "voronoi(obj, 3, feature=f2", "voronoi(obj, 3, feature=smooth", "voronoi(obj, 3, feature=edge", "voronoi(obj, 3, dim=2"] {
        for detail in ["0", "1.4", "2", "14.999", "1e9", "0-5", "q", "i"] {
            cases.push((format!("{tex}, detail={detail})"), with(format!("{tex}, detail={detail}, rough=0.7).color"))));
        }
        cases.push((format!("{tex}) all bad"), with(format!("{tex}, detail=i, rough=q, lac=i).color"))));
    }
    cases.push(("bad point".into(), with("noise(vec(q,i,1e38), 1e30).color + voronoi(vec(q,i,1e38), 1e30).color + white(vec(i,q,0)).color + brick(vec(i,q,1e38))".into())));
    let sum = |n: usize| format!("s = 0; for k in 0..{n} {{ s += sin(s*1.3+obj.x+k) }}; base = vec3(s)");
    cases.push(("most operations".into(), sum(810)));
    let pts: Vec<[[f32; 4]; 2]> = (0..64).map(|i| [[(i % 8) as f32 * 0.5 - 1.9, (i / 8) as f32 * 0.5 - 1.9, 0.3, 0.2], [0.0, 0.0, 1.0, 0.7]]).collect();
    for (name, src) in cases {
        let g = kiln_mat::graph(&src, &[]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let p = match kiln_mat::compile(&g, &kiln_ir::Material::new(kiln_ir::Id(1), "m")) {
            Ok(p) => p,
            Err(e) => {
                // refused with words, never a crash
                assert!(e.msg.contains("too heavy") || e.msg.contains("limit"), "{name}: {}", e.msg);
                continue;
            }
        };
        let t = std::time::Instant::now();
        let r = ctx.kiln_mat_eval(&p.words, p.load, &pts).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(r.iter().flatten().all(|v| v.is_finite()), "{name}: {:?}", r.iter().find(|v| !v.iter().all(|x| x.is_finite())));
        assert!(t.elapsed().as_secs_f32() < 20.0, "{name}: {:?}", t.elapsed());
    }
}

#[test]
fn blended_triangles_at_the_same_depth_draw_the_same_on_every_load() {
    let Some(mut s) = session() else { return };
    // ten sheets in one plane, each a colour of its own: the last one drawn wins, whatever the GPU's tree looks like
    let mut t = String::from("mat m base=1,1,1\n");
    for i in 0..10 {
        let c = i as f32 / 9.0;
        t += &format!("mat s{i} base={c},{},0.5,0.6 rough=1 alpha=blend\nmesh q{i} plane size=1.2 mat=s{i}\nobj Q{i} mesh=q{i} pos=0,-0.4,0.6 rot=90,0,0\n", 1.0 - c);
    }
    let first = shot(&mut s, &t, 0, &fast());
    for _ in 0..7 {
        assert!(shot(&mut s, &t, 0, &fast()) == first);
    }
}

/// The path tracer stops in front of every graph (kiln patch m15), and in a scene with cut-outs by graph at every ray as
/// well, then goes on with the same random numbers. So graphs that say what the plain materials say must give the same
/// picture, whatever else is on the path: coat, glass, skin, leaves, lamps, fog, a lens, motion, many samples.
#[test]
fn a_path_that_stops_for_graphs_ends_in_the_same_picture() {
    if modes().len() < 2 {
        return;
    }
    let Some(mut s) = session() else { return };
    // a sky with a sun in it, so that the world is a light of its own
    let dir = std::env::temp_dir().join(format!("kiln_mat_sky_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut sky = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
    (0..32).for_each(|i| sky.extend(if i == 10 { [250, 220, 180, 134] } else { [90, 110, 150, 127] }));
    std::fs::write(dir.join("sky.hdr"), sky).expect("write");
    // name, colour or light, the rest of the material, the object
    let things = [
        ("Floor", "base 0.5,0.5,0.45", "rough=0.2", "cube size=1", "pos=0,0,-0.05 scale=12,12,0.1"),
        ("Paint", "base 0.6,0.05,0.05", "rough=0.5 clearcoat=1 clearcoat_rough=0.05", "sphere r=0.6", "pos=-2.4,1.2,0.62"),
        ("Glass", "base 0.8,1,0.9", "rough=0.15 transmission=1 ior=1.45", "sphere r=0.6", "pos=-0.8,1.2,0.62"),
        ("Metal", "base 0.8,0.6,0.3", "rough=0.3 metal=1 aniso=0.6 aniso_rot=30", "sphere r=0.6", "pos=0.8,1.2,0.62"),
        ("Skin", "base 0.8,0.5,0.38", "rough=0.45 subsurface=1", "sphere r=0.6", "pos=2.4,1.2,0.62"),
        ("Leaf", "base 0.3,0.5,0.1", "rough=0.6 translucency=0.5", "cube size=1", "pos=-2.4,-0.7,0.62 scale=0.9,0.03,1.1 rot=0,0,25"),
        ("Lamp", "emit 1,0.5,0.1", "base=0,0,0", "sphere r=0.25", "pos=-0.8,-0.7,0.3"),
    ];
    let body = |way: usize| {
        let mut t = String::from("mat Clear transmission=1 rough=0.02\nmesh Clear sphere r=0.45 mat=Clear\nobj OClear mesh=Clear pos=0.8,-0.7,0.46\nmat m base=0,0,0\n\
             mat Face base=0.8,0.5,0.38 rough=0.45 subsurface=1\nmesh Face sphere r=0.45 mat=Face\nobj OFace mesh=Face pos=2.3,-0.7,0.46\n");
        for (n, colour, rest, mesh, place) in things {
            let (channel, v) = colour.split_once(' ').expect("two parts");
            let plain = if channel == "emit" { "emissive" } else { channel };
            t += &match way {
                0 => format!("mat {n} {plain}={v} {rest}\n"),
                2 => format!("mat {n} {plain}={v} {rest} alpha=mask\n"),
                1 => format!("mat {n} {{ {channel} = vec({v})+obj*0 }} {rest}\n"),
                _ => format!("mat {n} {{ {channel} = vec({v})+obj*0; alpha = 1+obj.x*0 }} {rest} alpha=mask\n"),
            };
            t += &format!("mesh {n} {mesh} mat={n}\nobj O{n} mesh={n} {place}\n");
        }
        t
    };
    let sun = "light Key sun strength=2 rot=50,0,-30";
    let area = "light Area area power=300 size=1.5 pos=3,-3,5 rot=35,25,0\nlight Bulb point power=80 pos=-3,-2,3";
    for (what, spp, world, more) in [
        ("day", 16, "world color=0.4,0.45,0.5", format!("cam Cam lens=35 pos=0,-9,4 rot=68,0,0\n{sun}\n{area}")),
        ("lens, 200 samples", 200, "world color=0.2,0.25,0.3", format!("cam Cam lens=35 pos=0,-9,4 rot=68,0,0 focus=OGlass fstop=2\n{area}")),
        // light rays from the fog, the skin and the point where the light leaves the skin again, to a lamp and the sky each
        ("fog under a sky", 16, "world hdri=\"sky.hdr\" fog=0.05 fog_color=0.8,0.85,0.9", format!("cam Cam lens=35 pos=0,-9,4 rot=68,0,0\n{area}")),
        ("motion", 16, "render shutter=0.5\nworld color=0.4,0.45,0.5", format!("cam Cam lens=35 pos=0,-9,4 rot=68,0,0\n{sun}\nclip go\ntrack go OPaint.pos linear 0:-2.4,1.2,0.62 12:0,1.2,1.6")),
    ] {
        for denoise in [kiln_ir::Denoise::Off, kiln_ir::Denoise::Kiln] {
            let req = RenderRequest { denoise, ..RenderRequest::pt(256, 192, spp) };
            let [plain, graph, solid, holes] = [0, 1, 2, 3].map(|way| {
                let t = format!("kiln 1\nscene t\ntimeline fps=24 frames=0..23\n{world}\n{}{more}\n", body(way));
                let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(&dir)).expect("load");
                let f = s.render_frame(6, &req).expect("render").rgba;
                if way == 3 {
                    // on Metal a ray function that grew too large for these kernels leaves other pixels wrong in every picture (k182, k144)
                    let again = s.render_frame(6, &req).expect("render").rgba;
                    let off = f.as_chunks::<4>().0.iter().zip(again.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
                    assert_eq!(off, 0, "{what} {denoise:?}: pixels that are others when the same picture is drawn again");
                }
                s.unload(id).expect("unload");
                f
            });
            for (route, a, b) in [("graphs", &graph, &plain), ("graphs that could cut holes", &holes, &solid)] {
                let most = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max();
                eprintln!("{what} {denoise:?}, {route}: mean {:.4} most {most:?}", diff(a, b));
                assert!(diff(a, b) < 0.01, "{what} {denoise:?}, {route}: {}", diff(a, b));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// More than 512 pixels both ways: the paths of a scene with graphs are traced in tiles.
#[test]
fn a_large_picture_with_graphs_has_every_tile() {
    if modes().len() < 2 {
        return;
    }
    let Some(mut s) = session() else { return };
    let req = RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(700, 600, 2) };
    let a = shot(&mut s, "mat m base=0.8,0.2,0.1 rough=0.4", 0, &req);
    let b = shot(&mut s, "mat m { base = vec(0.8,0.2,0.1)+obj*0; alpha = 1+obj.x*0 } rough=0.4 alpha=mask", 0, &req);
    assert!(diff(&a, &b) < 0.05, "{}", diff(&a, &b));
}

/// Shadow rays, and in fast mode rays through glass, ask the material and not its graph how clear it is: a graph of one
/// value answers with it, and a graph that varies counts as solid there.
#[test]
fn a_graph_with_transmission_is_not_clear_glass_everywhere() {
    let Some(mut s) = session() else { return };
    let window = "mat pane base=1,1,1 rough=0 ior=1.45 transmission=1\nmesh w cube size=1 mat=pane\nobj W mesh=w pos=0,-1,0.8 scale=1.4,0.02,1.4";
    for req in modes() {
        for more in ["", window] {
            let mut shot = |m: &str| shot(&mut s, &format!("{m}\n{more}"), 0, &req);
            let (solid, glass) = (shot("mat m base=0.8,0.1,0.1"), shot("mat m base=0.8,0.1,0.1 transmission=1"));
            // what any graph costs here: fast mode hands the surface behind the window over with a little less precision
            let any = diff(&shot("mat m { rough = 0.5+obj.x*0 } base=0.8,0.1,0.1 rough=0.5"), &shot("mat m base=0.8,0.1,0.1 rough=0.5"));
            for (graph, want) in [("0", &solid), ("obj.x > 9", &solid), ("1", &glass)] {
                let got = diff(&shot(&format!("mat m {{ transmission = {graph} }} base=0.8,0.1,0.1")), want);
                eprintln!("{:?} transmission = {graph}, window {}: {got:.4}, any graph {any:.4}", req.mode, !more.is_empty());
                assert!(any < 0.15 && got < any + 0.05, "{:?} transmission = {graph}, window {}: {got}, any graph {any}", req.mode, !more.is_empty());
            }
            assert!(diff(&solid, &glass) > 1.0, "{:?}: the test sees the glass", req.mode);
            // half and half: the solid half throws the shadow of a solid panel, and a window shows it
            let half = shot("mat m { transmission = obj.x > 0 } base=0.8,0.1,0.1");
            let left = |f: &[u8]| (0..R).flat_map(|y| (R / 4..R * 7 / 16).map(move |x| (x, y))).map(|(x, y)| px(f, x, y)).collect::<Vec<_>>().concat();
            assert!(diff(&left(&half), &left(&solid)) < 6.0, "{:?} left half, window {}: {}", req.mode, !more.is_empty(), diff(&left(&half), &left(&solid)));
        }
    }
}

/// Toon, unlit and opaque materials take the channels they have a place for, and say which ones they leave out.
#[test]
fn toon_unlit_and_opaque_materials_take_their_part_of_a_graph() {
    let Some(mut s) = session() else { return };
    let ramp = "ramp R constant 0:#404040 0.4:#ffffff\n";
    for req in modes() {
        for (graph, plain) in [
            ("base = vec(0.8,0.3,0.1)+obj*0; rough = 0.1; emit = #ffffff; alpha = obj.x*0 } toon=R", "base=0.8,0.3,0.1 toon=R"),
            ("base = vec(0.8,0.3,0.1)+obj*0; rough = 0.1; emit = #ffffff } unlit=true", "base=0.8,0.3,0.1 unlit=true"),
            ("base = vec(0.8,0.3,0.1)+obj*0; alpha = obj.x*0 } alpha=opaque", "base=0.8,0.3,0.1"),
            ("base = base+obj*0 } base=0.8,0.3,0.1 toon=R", "base=0.8,0.3,0.1 toon=R"),
        ] {
            let (a, b) = (shot(&mut s, &format!("{ramp}mat m {{ {graph}"), 0, &req), shot(&mut s, &format!("{ramp}mat m {plain}"), 0, &req));
            assert!(diff(&a, &b) < 0.05, "{:?} {graph}: {}", req.mode, diff(&a, &b));
        }
    }
    let id = s.load(&scene(&format!("{ramp}mat m {{ base = obj; bump = obj.x }} toon=R")), &mut Assets::new(".")).expect("load");
    let told = &s.shot_info(id).expect("info").warnings;
    assert!(told.iter().any(|w| w.contains("mat m") && w.contains("bump")), "{told:?}");
    s.unload(id).expect("unload");
}

/// A normal map on the back of a sheet leans as in Cycles: the front's normal, turned around as a whole.
#[test]
fn a_normal_map_leans_the_same_way_seen_from_behind() {
    let Some(mut s) = session() else { return };
    for (rot, side) in [(90, "+"), (-90, "-")] {
        let mut shot = |g: &str| {
            let t = format!(
                "kiln 1\nscene t\nworld color=0.1,0.1,0.1\nmat m {{ normal = {g} }} base=0.7,0.7,0.7 rough=0.6\nmesh p plane size=1.6 mat=m\n\
                 obj P mesh=p rot={rot},0,0\ncam Cam lens=35 pos=0,-3,0 rot=90,0,0\nlight Key sun strength=3 rot=90,0,-50\n"
            );
            let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}")), &mut Assets::new(".")).expect("load");
            let f = s.render_frame(0, &fast()).expect("render").rgba;
            s.unload(id).expect("unload");
            f
        };
        let (map, want, flat) = (shot("normalmap(vec(0.75,0.5,0.933))"), shot(&format!("normalize(nrm*0.866 {side} tangent*0.5)")), shot("nrm"));
        assert!(diff(&map, &want) < 0.1 && diff(&map, &flat) > 1.0, "rot {rot}: {} and {}", diff(&map, &want), diff(&map, &flat));
    }
}

/// `fresnel(ior)` below 1, as from water to air: everything reflects past the critical angle, as in Cycles.
#[test]
fn fresnel_below_one_has_a_critical_angle() {
    let Some(mut s) = session() else { return };
    let mut shot = |g: &str| {
        let t = format!(
            "kiln 1\nscene t\nworld color=0,0,0\nmat m {{ emit = {g} }} base=0,0,0\nmesh p plane size=1.6 mat=m\n\
             obj P mesh=p rot=90,0,60\ncam Cam lens=35 pos=0,-3,0 rot=90,0,0\n"
        );
        let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}")), &mut Assets::new(".")).expect("load");
        let f = s.render_frame(0, &fast()).expect("render").rgba;
        s.unload(id).expect("unload");
        f
    };
    let (got, all, none) = (shot("vec(1,1,1)*fresnel(0.75)"), shot("vec(1,1,1)"), shot("vec(0,0,0)"));
    assert!(diff(&got, &all) < 0.5 && diff(&all, &none) > 5.0, "{} and {}", diff(&got, &all), diff(&all, &none));
}
