//! Fog: bodies (`mat volume=`), height fog, uneven and drifting fog. Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;
const HEAD: &str = "kiln 1\n\
         scene t\n\
         timeline fps=24 frames=0..48\n\
         render res=64x64 view=Standard\n\
         mat far base=0,0,0\n\
         mesh far cube size=0.1\n\
         obj far mesh=far mat=far pos=0,50,-20\n\
         cam C pos=0,-5,0 rot=90,0,0 lens=100\n";

/// Scene, and the mean linear colour of its middle 11 x 11 pixels in Blender Cycles (kiln render --mode blender
/// --engine cycles --spp 2048, frame 24).
const CYCLES: &[(&str, &str, [f64; 3])] = &[
    // a turned box
    ("box", "light sun sun rot=50,0,40 strength=3 color=1,0.8,0.6 angle=1\n\
         mat v volume=1 volume_color=0.9,0.8,1\n\
         mesh m cube size=1\n\
         obj m mesh=m mat=v rot=0,0,30", [0.1315, 0.1015, 0.1014]),
    // six more scatterings
    ("box_b", "world color=0,0,0 fog_bounces=6\n\
         light sun sun rot=50,0,40 strength=3 color=1,0.8,0.6 angle=1\n\
         mat v volume=3 volume_color=0.9,0.8,1\n\
         mesh m cube size=1\n\
         obj m mesh=m mat=v rot=0,0,30", [0.2293, 0.1434, 0.1763]),
    // a soft, uneven, drifting ball
    ("ball", "light sun sun rot=50,0,40 strength=3 color=1,0.8,0.6 angle=1\n\
         mat v volume=4 volume_soft=0.7 volume_noise=1 volume_noise_size=0.35 volume_wind=0.5,0,0.2\n\
         mesh m sphere r=0.6 segments=48 rings=24\n\
         obj m mesh=m mat=v scale=1,1,0.8", [0.1275, 0.1070, 0.0866]),
    // a tilted cylinder with a lamp behind it
    ("tube", "light p point pos=0,1.5,0.3 radius=0.05 power=40\n\
         mat v volume=1.5 volume_aniso=0.6\n\
         mesh m cylinder r=0.4 depth=1.2 verts=64\n\
         obj m mesh=m mat=v rot=35,0,0", [0.3377, 0.3377, 0.3378]),
    // height fog under a sun and sky
    ("low", "world color=0.2,0.3,0.4 fog=0.3 fog_height=0.6 fog_base=-0.3 fog_aniso=0.3\n\
         light sun sun rot=50,0,40 strength=3 color=1,0.8,0.6 angle=1", [0.1740, 0.1870, 0.2003]),
    // uneven fog in a box under an area light
    ("patchy", "world color=0,0,0 fog=0.25 fog_noise=0.8 fog_noise_size=0.7 fog_min=-3,-3,-3 fog_max=3,4,3\n\
         light a area pos=0,0,2.5 size=1,1 power=60", [0.0547, 0.0547, 0.0547]),
    // the shadow of a black body of fog on a floor
    ("shade", "light sun sun rot=0,0,0 strength=3 angle=1\n\
         mat v volume=1.2 volume_color=0,0,0\n\
         mesh m cube size=1\n\
         obj m mesh=m mat=v pos=0,0,1.6\n\
         mat w base=0.8,0.8,0.8 rough=1\n\
         mesh f plane size=6\n\
         obj f mesh=f mat=w rot=30,0,0", [0.2363, 0.2367, 0.2363]),
];

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

fn load(s: &mut Session, rest: &str) {
    let t = format!("{HEAD}{rest}\n");
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
}

fn pt(spp: u32) -> RenderRequest {
    RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, spp) }
}

/// Mean linear colour of the middle 11 x 11 pixels.
fn mean(f: &Frame) -> [f64; 3] {
    mean_at(f, N / 2, N / 2)
}

/// Mean linear colour of the 11 x 11 pixels around one.
fn mean_at(f: &Frame, px: u32, py: u32) -> [f64; 3] {
    let mut c = [0.0; 3];
    for y in py - 5..=py + 5 {
        for x in px - 5..=px + 5 {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * N + x) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    c.map(|c| c / 121.0)
}

#[test]
fn fog_is_as_bright_as_in_cycles() {
    let Some(mut s) = session() else { return };
    let mut bad = Vec::new();
    for (name, scene, want) in CYCLES {
        load(&mut s, scene);
        s.set_frame(24).unwrap();
        for (mode, req, rel, abs) in [("pt", pt(1024), 0.05, 0.004), ("fast", RenderRequest::fast_final(N, N, 64), 0.08, 0.006)] {
            let got = mean(&s.render(&req).unwrap());
            eprintln!("{name} {mode}: {got:.4?}, Cycles {want:.4?}");
            if got.iter().zip(want).any(|(g, w)| (g - w).abs() > rel * w + abs) {
                bad.push(format!("{name} {mode}: {got:.4?} instead of {want:.4?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Glowing meshes outside of the picture and the fog they light: a ball in a body of fog, a cube in fog with more scatterings
/// next to a sun and a sky, twenty balls (more than are aimed at one by one), and the linear colour in Blender Cycles (4096 spp).
/// Path tracer only: EEVEE lights no fog by glowing meshes either.
#[test]
fn glowing_meshes_light_the_fog_as_in_cycles() {
    let Some(mut s) = session() else { return };
    let many: String = (0..20)
        .map(|i| {
            let (m, x, y, z) = (["g", "h"][i % 2], -1.9 + 0.2 * i as f32, 0.3 * (i % 3) as f32, if i % 4 < 2 { 0.5 } else { -0.5 });
            format!("obj b{i} mesh=b mat={m} pos={x:.2},{y:.1},{z}\n")
        })
        .collect();
    let mut bad = Vec::new();
    for (name, scene, want) in [
        ("ball", "mat v volume=0.6 volume_color=0.9,0.8,1\nmesh m cube size=2\nobj m mesh=m mat=v\n\
                  mat g base=0,0,0 emit=1,0.7,0.4 emit_strength=60\nmesh b sphere r=0.1 segments=32 rings=16\n\
                  obj b mesh=b mat=g pos=0.45,0,0.2", [0.1898, 0.1285, 0.1044]),
        ("cube", "world color=0.05,0.1,0.2 fog=0.15 fog_bounces=2 fog_aniso=0.4\nlight sun sun rot=50,0,40 strength=1 angle=1\n\
                  mat g base=0,0,0 emit=1,0.3,0.2 emit_strength=8\nmesh b cube size=1\nobj b mesh=b mat=g pos=1.2,1,0 rot=0,0,25", [0.2272, 0.0684, 0.0455]),
        ("twenty", &format!("world color=0,0,0 fog=0.2\nmat g base=0,0,0 emit=0.4,0.7,1 emit_strength=80\n\
                  mat h base=0,0,0 emit=1,0.5,0.1 emit_strength=30\nmesh b sphere r=0.05 segments=24 rings=12\n{many}"), [0.0623, 0.0714, 0.0834]),
    ] {
        load(&mut s, scene);
        let got = mean(&s.render(&pt(1024)).unwrap());
        eprintln!("{name}: {got:.4?}, Cycles {want:.4?}");
        if got.iter().zip(&want).any(|(g, w): (&f64, &f64)| (g - w).abs() > 0.05 * w + 0.002) {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A body follows its object, hides with it, and its noise drifts with the time: jumping to a frame gives the picture
/// of a fresh session.
#[test]
fn fog_bodies_move_hide_and_drift() {
    let Some(mut s) = session() else { return };
    let sun = "world color=0,0,0\nlight sun sun rot=50,0,40 strength=3 angle=1\nmesh m sphere r=0.6\n";
    let moving = format!(
        "{sun}mat v volume=4\nobj m mesh=m mat=v\nclip c\ntrack c m.pos linear 0:0,0,0 24:3,0,0"
    );
    load(&mut s, &moving);
    let there = mean(&s.render(&pt(64)).unwrap())[0];
    s.set_frame(24).unwrap();
    let gone = mean(&s.render(&pt(64)).unwrap())[0];
    s.set_frame(0).unwrap();
    let back = mean(&s.render(&pt(64)).unwrap())[0];
    assert!(there > 0.05 && gone < 1e-3 && (back - there).abs() < 0.01, "{there} {gone} {back}");

    load(&mut s, &format!("{sun}mat v volume=4\nobj m mesh=m mat=v hide=true"));
    assert!(mean(&s.render(&pt(16)).unwrap())[0] < 1e-3);

    let windy = format!("{sun}mat v volume=6 volume_noise=1 volume_noise_size=0.5 volume_wind=2,0,0\nobj m mesh=m mat=v");
    let mut at = |fresh: bool, frame: i64| {
        if fresh {
            load(&mut s, &windy);
        }
        s.set_frame(frame).unwrap();
        mean(&s.render(&pt(256)).unwrap())[0]
    };
    let (a, b) = (at(true, 0), at(false, 12));
    let c = at(true, 12);
    assert!((a - b).abs() > 0.01 && (b - c).abs() < 0.005, "{a} {b} {c}");
}

/// `draw=fog`: a particle is a ball with the density (1 - d²/r²)² of its material's, so a ray that passes its middle at
/// the distance b meets 16/15 r (1 - b²/r²)^2.5 of it. The particles drift, and the fog with them.
#[test]
fn particles_drawn_as_fog_dim_what_is_behind_them() {
    let Some(mut s) = session() else { return };
    let ball = |vel: f32| {
        format!(
            "world color=1,1,1\nmat v volume=2.5 volume_color=0,0,0\n\
             particles S pos=0,0,0 from=point burst=0:1 vel={vel},0,0 gravity=0 life=9 size=1.2 draw=fog mat=v lights=0"
        )
    };
    let (r, m) = (0.6f64, 36.0 / 100.0 * 5.0 / f64::from(N)); // radius, metres to a pixel
    let mut want = 0.0;
    for (x, y) in (-5..=5).flat_map(|y| (-5..=5).map(move |x| (f64::from(x) - 0.5, f64::from(y) - 0.5))) {
        let b = (x * x + y * y) * m * m / (r * r);
        want += (-2.5 * 16.0 / 15.0 * r * (1.0 - b).max(0.0).powf(2.5)).exp() / 121.0;
    }
    for (mode, req) in [("pt", pt(256)), ("fast", RenderRequest::fast_final(N, N, 64))] {
        load(&mut s, &ball(0.0));
        s.set_frame(24).unwrap();
        let there = mean(&s.render(&req).unwrap())[0];
        load(&mut s, &ball(2.0));
        s.set_frame(24).unwrap();
        let gone = mean(&s.render(&req).unwrap())[0];
        s.set_frame(1).unwrap();
        let back = mean(&s.render(&req).unwrap())[0];
        eprintln!("{mode}: light behind a ball of fog {there:.4}, by its formula {want:.4}; when it is gone {gone:.4}, back {back:.4}");
        assert!((there - want).abs() < 0.02, "{mode}: {there} instead of {want}");
        assert!(gone > 0.99 && (back - want).abs() < 0.05, "{mode}: {gone} {back}");
    }
}

/// A very dense ball at the end of a long, almost empty box of particle fog hides what is behind it and casts a full
/// shadow. The box is long because a second particle has drifted off to its near end. Once the path tracer gave up after
/// 256 steps, half a metre into that box, and dense smoke glowed.
#[test]
fn dense_smoke_far_into_its_box_is_not_seen_through() {
    let Some(mut s) = session() else { return };
    let smoke = |pos: &str, vel: &str| {
        format!(
            "mat v volume=400 volume_color=0,0,0\n\
             particles S pos={pos} from=point burst=0:1,24:1 vel={vel} gravity=0 life=9 size=1.2 draw=fog mat=v lights=0"
        )
    };
    let sun = "world color=0,0,0\nlight sun sun rot=0,0,0 strength=3 angle=1\nmat w base=0.8,0.8,0.8 rough=1\n\
               mesh f plane size=6\nobj f mesh=f mat=w rot=30,0,0";
    let seen = [
        ("the white world behind it", "world color=1,1,1".to_string(), smoke("0,0,0", "3,-4,0")),
        ("the floor in its shadow", sun.to_string(), smoke("0,0,4", "4,0,-3.5")),
    ];
    for (name, open, smoke) in &seen {
        for (mode, req) in [("pt", pt(64)), ("fast", RenderRequest::fast_final(N, N, 32))] {
            let mut look = |rest: &str| {
                load(&mut s, rest);
                s.set_frame(24).unwrap();
                mean(&s.render(&req).unwrap())[0]
            };
            let (bare, hidden) = (look(open), look(&format!("{open}\n{smoke}")));
            eprintln!("{mode}, {name}: {bare:.4} without the smoke, {hidden:.4} with it");
            assert!(bare > 0.3 && hidden < 0.02 * bare, "{mode}, {name}: {bare} {hidden}");
        }
    }
}

/// A scene that has nothing but fog, or nothing at all, renders (the ray tracing scene has no object then).
#[test]
fn fog_alone_is_a_scene() {
    let Some(mut s) = session() else { return };
    let bare = |rest: &str| {
        let t = format!(
            "kiln 1\nscene t\nrender res=64x64 view=Standard\nworld color=0,0,0\nlight sun sun rot=50,0,40 strength=3 angle=1\n\
             cam C pos=0,-5,0 rot=90,0,0 lens=100\nmat v volume=4\nmesh m sphere r=0.6\n{rest}\n"
        );
        kiln_lang::parse(&t).unwrap()
    };
    for (mode, req) in [("pt", pt(64)), ("fast", RenderRequest::fast_final(N, N, 16))] {
        let mut look = |rest: &str| {
            s.load(&bare(rest), &mut Assets::new(".")).unwrap();
            mean(&s.render(&req).unwrap())[0]
        };
        let (ball, helped) = (look("obj m mesh=m mat=v"), look("obj m mesh=m mat=v\nobj far mesh=m pos=0,50,-20 scale=0.01"));
        assert!(ball > 0.05 && (ball / helped - 1.0).abs() < 0.03, "{mode}: {ball} {helped}");
        assert!(look("obj m mesh=m mat=v hide=true") < 1e-3, "{mode}");
        assert!(look("") < 1e-3, "{mode}");
    }
}

/// How much of a bright wall is left behind fog, against the exact number. Each of them was wrong once: a box of world
/// fog went on up to the body behind it, a small dense body in a wide thin fog fell between the steps, bodies ended
/// 60 m away, a cylinder was a box.
#[test]
fn fog_dims_what_is_behind_it() {
    let Some(mut s) = session() else { return };
    let wall = "mat wall base=0,0,0 rough=1 specular=0 emit=1,1,1 emit_strength=0.8\nmesh wall plane size=400\n\
                obj wall mesh=wall mat=wall pos=0,150,0 rot=90,0,0";
    let cube = |rho: f32, size: f32, y: f32| format!("mat v volume={rho} volume_color=0,0,0\nmesh m cube size={size}\nobj m mesh=m mat=v pos=0,{y},0");
    let tube = "mat v volume=2 volume_color=0,0,0\nmesh m cylinder r=0.75 depth=1 verts=64\nobj m mesh=m mat=v";
    let cases = [
        ("a box of fog, then a thin cube", format!("world color=0,0,0 fog_color=0,0,0 fog=0.3 fog_min=-9,-4,-9 fog_max=9,0,9\n{}", cube(0.05, 5.0, 17.5)), 32, 4.0 * 0.3 + 0.25),
        ("a dense cube in wide thin fog", format!("world color=0,0,0 fog_color=0,0,0 fog=0.01 fog_min=-60,-60,-60 fog_max=60,60,60\n{}", cube(1.5, 1.0, -1.0)), 32, 0.6 + 1.5),
        ("a cube far away in thin fog", format!("world color=0,0,0 fog_color=0,0,0 fog=0.004\n{}", cube(0.5, 4.0, 35.0)), 32, 0.24 + 2.0),
        ("a cube beyond the end of the fog", format!("world color=0,0,0 fog_color=0,0,0 fog=0.004\n{}", cube(0.25, 8.0, 80.0)), 32, 0.24 + 2.0),
        ("a tube from its end", format!("world color=0,0,0\n{tube} rot=90,0,0"), 32, 2.0),
        ("the corner around the tube", format!("world color=0,0,0\n{tube} rot=90,0,0"), 57, 0.0),
        ("a tube from the side", format!("world color=0,0,0\n{tube}"), 32, 3.0),
    ];
    let mut bad = Vec::new();
    for (name, scene, at, tau) in &cases {
        load(&mut s, &format!("{wall}\n{scene}"));
        let want = 0.8 * f64::exp(-tau);
        for (mode, req) in [("pt", pt(256)), ("fast", RenderRequest::fast_final(N, N, 64))] {
            // `fast` four times: on Apple cards some pictures were right and others up to a third too dark (k144)
            for _ in 0..if mode == "fast" { 4 } else { 1 } {
                let got = mean_at(&s.render(&req).unwrap(), *at, *at)[1];
                eprintln!("{name}, {mode}: {got:.4}, exact {want:.4}");
                if (got - want).abs() > 0.03 * want + 0.003 {
                    bad.push(format!("{name}, {mode}: {got:.4} instead of {want:.4}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// `world fog_over=`: over a slope the haze follows the ground, as the integral along the ray says; over flat ground
/// 300 m up it looks like height fog over z = 0.
#[test]
fn haze_lies_on_the_ground() {
    let Some(mut s) = session() else { return };
    let mut bad = Vec::new();
    let mut check = |name: &str, got: f64, want: f64, off: f64| {
        eprintln!("{name}: {got:.4}, expected {want:.4}");
        if (got - want).abs() > off * want + 0.003 {
            bad.push(format!("{name}: {got:.4} instead of {want:.4}"));
        }
    };
    let modes = || [("pt", pt(256)), ("fast", RenderRequest::fast_final(N, N, 64))];
    // the ground rises by 30 degrees towards a glowing card; `base` metres of it lie in full haze
    let slope = |fog: &str| {
        format!("kiln 1\nscene t\nrender res=64x64 view=Standard\nworld color=0,0,0 fog=0.5 fog_color=0,0,0 fog_height=1.5 {fog}\n\
                 mat g base=0,0,0 specular=0\nmesh g plane size=60 mat=g\nobj Ground mesh=g rot=0,-30,0\n\
                 mat w base=0,0,0 specular=0 emit=1,1,1 emit_strength=0.8\nmesh w plane size=0.5 mat=w\nobj Card mesh=w pos=1,0,1 rot=0,-90,0\n\
                 cam C pos=-8,0,1 rot=90,0,-90 lens=300\n")
    };
    let depth = |base: f64| {
        let n = 9000;
        let rho = |x: f64| 0.5 * f64::exp(-(1.0 - x * f64::tan(30f64.to_radians()) - base).max(0.0) / 1.5);
        (0..n).map(|i| rho(-8.0 + (f64::from(i) + 0.5) * 9.0 / f64::from(n))).sum::<f64>() * 9.0 / f64::from(n)
    };
    for (name, fog, tau) in [
        ("from z = 0", "", 4.5 * f64::exp(-1.0 / 1.5)),
        ("over the ground", "fog_over=Ground", depth(0.0)),
        ("over the ground, 2 m in full haze", "fog_over=Ground fog_base=2", depth(2.0)),
        ("uneven over the ground", "fog_over=Ground fog_noise=0.001", depth(0.0)),
    ] {
        s.load(&kiln_lang::parse(&slope(fog)).unwrap(), &mut Assets::new(".")).unwrap();
        for (mode, req) in modes() {
            check(&format!("{name}, {mode}"), mean(&s.render(&req).unwrap())[1], 0.8 * f64::exp(-tau), 0.03);
        }
    }
    let flat = |z: f32, fog: &str| {
        format!("kiln 1\nscene t\nrender res=64x64 view=Standard\nworld color=0.2,0.3,0.4 fog=0.3 fog_color=0.9,0.95,1 fog_height=0.8 fog_base=0.2 {fog}\n\
                 light sun sun rot=50,0,40 strength=3 angle=1\nmat g base=0.4,0.3,0.2 rough=1 specular=0\nmesh g plane size=60 mat=g\nobj Ground mesh=g pos=0,0,{z}\n\
                 mesh b cube size=1 mat=g\nobj Block mesh=b pos=0.6,0,{}\ncam C pos=0,-8,{} rot=83,0,0 lens=60\n", z + 0.5, z + 1.5)
    };
    for (mode, req) in modes() {
        let [a, b] = [flat(0.0, ""), flat(300.0, "fog_over=Ground")].map(|t| {
            s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
            let f = s.render(&req).unwrap();
            [16, 32, 48].map(|y| mean_at(&f, 24, y)[1])
        });
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            check(&format!("sun and sky, part {i}, {mode}"), b, *a, 0.03);
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// With `fog_bounces` a path may leave for the fog before it meets a surface: the pictures for the denoiser and the
/// compositor are without holes all the same.
#[test]
fn surfaces_behind_scattering_fog_keep_their_passes() {
    let Some(mut s) = session() else { return };
    s.set_passes(true);
    load(&mut s, "world color=0.2,0.3,0.4 fog=0.3 fog_bounces=4\nlight sun sun rot=50,0,40 strength=3\n\
                  mat w base=0.8,0.2,0.1 rough=1\nmesh f plane size=60\nobj f mesh=f mat=w rot=90,0,0");
    for spp in [16, 200] {
        s.render(&RenderRequest::pt(N, N, spp)).unwrap();
        let p = s.passes().unwrap();
        let bad = p.depth.iter().zip(&p.normal).filter(|(z, n)| (z[0] - 5.0).abs() > 0.02 || (n[1] + 1.0).abs() > 0.01).count();
        assert_eq!(bad, 0, "{spp} samples: pixels without a depth of 5 m or the wall's normal");
    }
}

/// Floor, skin and fur in a box of fog, in height fog and behind and under a puff in thin world fog: fast against pt.
#[test]
fn surfaces_in_fog_look_the_same_in_fast_and_pt() {
    let Some(mut s) = session() else { return };
    let fogs = [
        ("clear", "world color=0.3,0.4,0.5"),
        ("box", "world color=0.3,0.4,0.5 fog=0.25 fog_min=-2,-2,-1 fog_max=2,2,1.5"),
        ("height", "world color=0.3,0.4,0.5 fog=0.4 fog_height=0.7 fog_base=-0.5"),
        ("puff", "world color=0.3,0.4,0.5 fog=0.04\nmat v volume=2\nmesh v sphere r=0.35\nobj v mesh=v mat=v pos=0.1,-0.6,0.45"),
    ];
    let things = [
        ("floor", "mat m base=0.6,0.5,0.4 rough=0.9 specular=0\nobj b mesh=b mat=m"),
        ("skin", "mat m base=0.8,0.5,0.38 rough=0.5 subsurface=1 subsurface_radius=0.05,0.02,0.01\nobj b mesh=b mat=m"),
        ("fur", "mat m base=0.3,0.2,0.1 rough=1 specular=0\nmat h base=0.6,0.45,0.3 rough=0.3\nobj b mesh=b mat=m\n\
                 strands b count=60000 length=0.08 width=0.004 mat=h"),
    ];
    let mut bad = Vec::new();
    for (thing, t) in &things {
        let mut clear = 1.0;
        for (fog, w) in &fogs {
            load(&mut s, &format!("{w}\nlight sun sun rot=50,0,40 strength=2 angle=2\nlight p point pos=-0.8,-1.2,0.9 radius=0.05 power=15\n\
                                   mesh b sphere r=0.6 segments=64 rings=32\n{t}"));
            let [a, b] = [pt(1024), RenderRequest::fast_final(N, N, 128)].map(|r| mean(&s.render(&r).unwrap()));
            let ratio = b.iter().sum::<f64>() / a.iter().sum::<f64>();
            if *fog == "clear" {
                clear = ratio;
            }
            eprintln!("{thing} in {fog}: pt {a:.4?}, fast {b:.4?}, fast / pt {ratio:.3}");
            // the light of the fog itself is the same in both, so the more of it, the closer to 1
            if ratio < clear.min(1.0) - 0.06 || ratio > clear.max(1.0) + 0.06 {
                bad.push(format!("{thing} in {fog}: {ratio:.3}, in clear air {clear:.3}"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
