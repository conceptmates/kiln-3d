//! Particles against closed-form answers, exact counts, contact, determinism and hostile input.
use kiln_phys::cloud::{Cloud, FrameOut, View};
use kiln_phys::Baked;

fn try_bake(src: &str) -> Result<Baked, String> {
    let s = kiln_lang::parse(&format!("kiln 1\nscene t\n{src}")).map_err(|e| e[0].to_string())?;
    kiln_io::phys::bake(
        &s,
        &mut kiln_io::glb::Assets::new("."),
        kiln_io::phys::Cache::Off,
    )
    .map_err(|e| e.to_string())
}
fn bake(src: &str) -> Baked {
    try_bake(src).unwrap()
}
fn cloud<'a>(b: &'a Baked, n: &str) -> &'a Cloud {
    b.clouds.iter().find(|c| c.name == n).unwrap()
}
fn at(b: &Baked, n: &str, f: usize) -> FrameOut {
    (*cloud(b, n).data.read(f).unwrap()).clone()
}
fn pos(f: &FrameOut, i: usize) -> [f64; 3] {
    [f.pos[0][i] as f64, f.pos[1][i] as f64, f.pos[2][i] as f64]
}
const T: &str = "timeline fps=24 frames=0..48\n";

#[test]
fn ballistic_path_is_the_parabola() {
    for steps in [1, 2, 8] {
        let b = bake(&format!(
            "{T}particles P burst=0:1 life=9 vel=3,0,8 steps={steps} draw=streak\n"
        ));
        let mut worst = 0f64;
        for f in 0..=48 {
            let t = f as f64 / 24.0;
            let p = pos(&at(&b, "P", f), 0);
            let want = [3.0 * t, 0.0, 8.0 * t - 4.905 * t * t];
            worst = (0..3).map(|i| (p[i] - want[i]).abs()).fold(worst, f64::max);
        }
        println!("ballistic, {steps} steps: worst {:.4} mm", worst * 1e3);
        assert!(worst < 1e-4, "{worst}");
    }
}

/// The way of a particle while a shutter is open: the chords of its path on both sides, also for one that dies or is
/// born meanwhile, and at the first frame, which has nothing before it.
#[test]
fn steps_follow_the_path() {
    let b = bake(&format!(
        "{T}particles P burst=0:1,10:1 life=0.5 vel=6,0,0 gravity=0 draw=streak\n"
    ));
    let c = cloud(&b, "P");
    // half of a shutter of half a frame: 6 m/s / 24 / 4
    let want = 6.0 / 24.0 / 4.0;
    for f in [0.0, 5.0, 5.4, 10.0, 11.6, 21.0] {
        let s = c.steps(f, 0.25, 1).unwrap();
        assert_eq!(s.len(), c.at(f).unwrap().len());
        assert!(!s.is_empty(), "frame {f}");
        for [a, b] in s {
            for v in [a, b] {
                assert!((v[0] - want).abs() < 1e-5 && v[1].abs() + v[2].abs() < 1e-6, "frame {f}: {v:?}");
            }
        }
    }
    // up and down again within the shutter is not standing still
    let b = bake(&format!(
        "{T}mesh floor plane size=9\nobj Floor mesh=floor\nbody Floor passive\n\
         particles P pos=0,0,0.25 burst=0:1 life=9 vel=0,0,-6 gravity=0 hit=bounce bounce=1 draw=streak\n"
    ));
    let c = cloud(&b, "P");
    let [a, b] = c.steps(1.0, 0.9, 1).unwrap()[0];
    assert!(a[2] < -0.15 && b[2] > 0.15, "{a:?} {b:?}");
}

/// Reading frames in any order, again and again, gives the same as reading each once.
#[test]
fn kept_frames_are_the_right_ones() {
    let b = bake(&format!("{T}particles P rate=500 life=1 vel=1,0,3 spread=40 draw=dot\n"));
    let c = cloud(&b, "P");
    let once: Vec<_> = (0..=48).map(|f| at(&b, "P", f)).collect();
    for f in [3, 4, 3, 5, 40, 41, 4, 3, 3, 0, 48, 47] {
        assert!(*c.data.read(f).unwrap() == once[f], "frame {f}");
    }
    let m = c.at(20.5).unwrap();
    let i = m.id.binary_search(&once[21].id[0]).unwrap();
    let mid = (once[20].pos[0][i] + once[21].pos[0][0]) / 2.0;
    assert!((m.pos[0][i] - mid).abs() < 1e-6);
}

#[test]
fn drag_is_the_exponential() {
    let k = 1.7f64;
    let b = bake(&format!(
        "{T}physics wind=2,0,0\nparticles P burst=0:1 life=9 vel=0,5,8 drag=1.7 draw=streak\n"
    ));
    let mut worst = 0f64;
    for f in 0..=48 {
        let t = f as f64 / 24.0;
        let e = (1.0 - (-k * t).exp()) / k;
        let p = pos(&at(&b, "P", f), 0);
        let vt = -9.81 / k;
        let want = [2.0 * (t - e), 5.0 * e, vt * t + (8.0 - vt) * e];
        worst = (0..3).map(|i| (p[i] - want[i]).abs()).fold(worst, f64::max);
    }
    println!("drag and wind: worst {:.4} mm", worst * 1e3);
    assert!(worst < 1e-4, "{worst}");
}

#[test]
fn counts_are_exact() {
    // rate * time, whatever the step; life takes them away again
    let b = bake(&format!("{T}particles P rate=1000 life=0.5 steps=3 gravity=0\nparticles Q rate=37 life=99 frames=12..36\nparticles R burst=0:5,10:7,48:3 life=99\n"));
    for f in 0..=48usize {
        let t = f as f64 / 24.0;
        let n = at(&b, "P", f).len() as f64;
        let want = 1000.0 * t.min(0.5);
        assert!((n - want).abs() <= 1.01, "frame {f}: {n} for {want}");
        let q = (37.0 * (t.clamp(0.5, 1.5) - 0.5) + 1e-6).floor() as usize;
        assert_eq!(at(&b, "Q", f).len(), q, "frame {f}");
        let r = 5 + 7 * (f >= 10) as usize + 3 * (f >= 48) as usize;
        assert_eq!(at(&b, "R", f).len(), r, "frame {f}");
    }
    assert_eq!(b.report.particles[0].born, 2000);
    // even births inside the step: no clumps
    let f = at(
        &bake(&format!(
            "{T}particles P rate=240 life=9 vel=1,0,0 gravity=0 steps=1\n"
        )),
        "P",
        48,
    );
    let gap = (1..f.len())
        .map(|i| f.pos[0][i - 1] - f.pos[0][i])
        .fold((9f32, 0f32), |a, g| (a.0.min(g), a.1.max(g)));
    assert!(
        (gap.0 - 1.0 / 240.0).abs() < 1e-5 && (gap.1 - 1.0 / 240.0).abs() < 1e-5,
        "{gap:?}"
    );
}

#[test]
fn bounce_follows_restitution() {
    for e in [0.3f64, 0.6, 0.9] {
        let b = bake(&format!("{T}mesh f plane size=20\nobj F mesh=f\nbody F passive friction=0\nobj Q pos=0,0,1\nparticles Q burst=0:1 life=9 hit=bounce bounce={e} friction=0\n"));
        // fall 1 m, then the parabola after the first bounce
        let t0 = (2.0f64 / 9.81).sqrt();
        let v = e * 9.81 * t0;
        let mut worst = 0f64;
        for f in 0..=48 {
            let t = f as f64 / 24.0;
            let z = pos(&at(&b, "Q", f), 0)[2];
            let s = t - t0;
            let want = if s < 0.0 {
                1.0 - 4.905 * t * t
            } else if s < 2.0 * v / 9.81 {
                v * s - 4.905 * s * s
            } else {
                break;
            };
            worst = worst.max((z - want).abs());
        }
        println!(
            "bounce {e}: worst {:.3} mm until the second contact",
            worst * 1e3
        );
        assert!(worst < 2e-3, "{e}: {worst}");
    }
}

#[test]
fn slope_sticks_or_slides_by_friction() {
    // 30 degrees, friction (geometric mean) above and below tan 30 = 0.577
    let run = |mu: f64| {
        let b = bake(&format!("{T}mesh f plane size=40\nobj F mesh=f rot=0,30,0\nbody F passive friction={mu}\nobj P pos=0,0,0.001\nparticles P burst=0:1 life=9 hit=slide friction={mu}\n"));
        let (a, z) = (pos(&at(&b, "P", 2), 0), pos(&at(&b, "P", 48), 0));
        ((a[0] - z[0]).powi(2) + (a[2] - z[2]).powi(2)).sqrt()
    };
    let (th, t) = (30f64.to_radians(), 2.0f64);
    let hold = run(0.65);
    let g = |mu: f64| 9.81 * (th.sin() - mu * th.cos());
    let want = 0.5 * g(0.3) * (t * t - (2.0f64 / 24.0).powi(2));
    let slid = run(0.3);
    println!(
        "slope: above friction angle moved {:.3} mm; below {:.4} m, closed form {want:.4} m",
        hold * 1e3,
        slid
    );
    assert!(hold < 1e-3, "{hold}");
    assert!((slid / want - 1.0).abs() < 0.02, "{slid} {want}");
}

#[test]
fn fast_particles_do_not_tunnel() {
    // 50 m/s at a zero-thickness wall and a 5 mm box, straight and slanted, 1 step per frame (2 m per step)
    for wall in [
        "mesh w plane size=30\nobj W mesh=w rot=0,90,0 pos=5,0,0",
        "mesh w cube size=1\nobj W mesh=w pos=5,0,0 scale=0.005,30,30",
    ] {
        for hit in ["bounce", "slide", "stick"] {
            let b = bake(&format!("{T}{wall}\nbody W passive\nparticles P rate=2000 life=9 vel=50,0,0 spread=50 gravity=0 steps=1 hit={hit}\n"));
            let f = at(&b, "P", 24);
            let through = (0..f.len())
                .filter(|&i| {
                    pos(&f, i)[0] > 5.0 && pos(&f, i)[1].abs() < 14.0 && pos(&f, i)[2].abs() < 14.0
                })
                .count();
            assert_eq!(through, 0, "{hit} {wall}");
            assert!(b.report.particles[0].hits > 1000 && f.len() > 1900);
        }
    }
    // a wall that sweeps through standing particles takes them along
    let b = bake(&format!("{T}mesh w cube size=1\nobj W mesh=w pos=-3,0,0 scale=0.05,9,9\nclip c\ntrack c W.pos linear 0:-3,0,0 24:3,0,0\nbody W animated\nparticles P from=box area=2,2,2 burst=0:500 life=9 gravity=0 hit=bounce\n"));
    let f = at(&b, "P", 24);
    let behind = (0..f.len()).filter(|&i| pos(&f, i)[0] < 2.97).count();
    assert_eq!(behind, 0, "{} of 500", behind);
}

#[test]
fn nothing_rests_inside_a_collider() {
    let b = bake(&format!("{}mesh f plane size=9\nobj F mesh=f\nmesh s ico r=0.6 subdiv=3\nobj S mesh=s pos=0,0,0.6\nmesh c cube size=0.8\nobj C mesh=c pos=1.2,0,0.4 rot=0,0,20\nmesh t torus\nobj T mesh=t pos=-2,0,0.6\nbody F passive\nbody S passive\nbody C passive\nbody T passive shape=mesh\nobj P pos=0,0,3\nparticles P from=box area=6,3,1 burst=0:3000 life=99 hit=bounce bounce=0.4\n", "timeline fps=24 frames=0..120\n"));
    let f = at(&b, "P", 120);
    let mut deep = 0f64;
    let mut on_floor = 0;
    for i in 0..f.len() {
        let p = pos(&f, i);
        if p[0].abs() < 4.5 && p[1].abs() < 4.5 {
            deep = deep.max(-p[2]);
            on_floor += (p[2] < 1e-3) as usize;
        }
        // the ico sphere lies inside its circumscribed ball by up to a few mm
        let d = (p[0] * p[0] + p[1] * p[1] + (p[2] - 0.6).powi(2)).sqrt();
        deep = deep.max(0.6 * 0.97 - d);
        let (s, c) = (-20f64).to_radians().sin_cos();
        let (x, y) = (p[0] - 1.2, p[1]);
        let q = [x * c - y * s, x * s + y * c, p[2] - 0.4];
        deep = deep.max(q.iter().map(|v| 0.4 - v.abs()).fold(f64::MAX, f64::min));
    }
    println!(
        "rest: {} particles, {on_floor} on the floor, mean speed {:.4} m/s, deepest {:.4} mm",
        f.len(),
        b.report.particles[0].speed,
        deep * 1e3
    );
    assert_eq!(f.len(), 3000);
    assert!(deep <= 1e-6, "{deep}");
    assert!(on_floor > 1500);
}

const BUSY: &str = "timeline fps=24 frames=0..30\nphysics wind=1,0,0 gust=0.5\nmesh f plane size=9\nobj F mesh=f\nbody F passive\nmesh b cube size=0.5\nobj B mesh=b pos=0,0,1\nbody B active\nobj P pos=0,0,2\nparticles P from=box area=4,4,1 rate=20000..30000 life=0.5..2 hit=bounce drag=0.1..0.5 spin=-90..90 color=#f00,#0f0 seed=4\nforce P turbulence strength=3\nforce P vortex strength=2 to=B\nrule P vel += curl(pos*2)*0.3; size = 0.02*(1-age)*(1+noise(pos*3))\nparticles S from=hit:P count=1..3 vel=0,0,1 spread=60 life=0.3\nparticles E from=each:P rate=3 life=0.2\nparticles D from=death:S count=1 life=0.1\nparticles N from=birth:P count=0..1 life=0.2 inherit=0.5\nparticles K from=sphere burst=300 life=9 gravity=0\nforce K flock\n";

#[test]
fn same_bytes_on_any_number_of_threads() {
    let run = |n: usize| {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap();
        pool.install(|| {
            let b = bake(BUSY);
            let all: Vec<Vec<FrameOut>> = b
                .clouds
                .iter()
                .map(|c| (0..=30).map(|f| (*c.data.read(f).unwrap()).clone()).collect())
                .collect();
            (b.key, b.report, all)
        })
    };
    let (a, b, c) = (run(1), run(3), run(12));
    println!(
        "busy scene: {:?}",
        a.1.particles
            .iter()
            .map(|p| (p.name.as_str(), p.born, p.alive))
            .collect::<Vec<_>>()
    );
    assert!(
        a.1.particles.iter().all(|p| p.born > 100 && p.bad == 0),
        "{:?}",
        a.1.particles
    );
    assert!(a.1 == b.1 && a.1 == c.1);
    assert!(a.2 == b.2 && a.2 == c.2);
}

#[test]
fn cached_bake_is_the_same_and_the_key_follows_the_inputs() {
    let dir = std::env::temp_dir().join(format!("kiln-prt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let go = |src: &str| {
        let s = kiln_lang::parse(&format!("kiln 1\nscene t\n{src}")).unwrap();
        kiln_io::phys::bake(
            &s,
            &mut kiln_io::glb::Assets::new(&dir),
            kiln_io::phys::Cache::Use,
        )
        .unwrap()
    };
    let (a, b) = (go(BUSY), go(BUSY));
    assert!(a.particle_ms > 0.0 && b.particle_ms == 0.0);
    assert_eq!(a.report, b.report);
    let mem = bake(BUSY);
    for ((x, y), z) in a.clouds.iter().zip(&b.clouds).zip(&mem.clouds) {
        for f in [30, 0, 17] {
            let r = x.data.read(f).unwrap();
            assert!(r == y.data.read(f).unwrap() && r == z.data.read(f).unwrap());
        }
    }
    let c = go(&BUSY.replace("curl(pos*2)", "curl(pos*3)"));
    assert!(c.particle_ms > 0.0);
    // a damaged file is simulated again, not shown
    for e in std::fs::read_dir(dir.join(".kiln-cache/phys"))
        .unwrap()
        .flatten()
    {
        if e.path().extension().is_some_and(|x| x == "prt") {
            let mut v = std::fs::read(e.path()).unwrap();
            let n = v.len();
            v[n - 40] ^= 1;
            std::fs::write(e.path(), v).unwrap();
        }
    }
    assert!(go(BUSY).particle_ms > 0.0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn turbulence_keeps_a_sane_energy() {
    // curl noise pushes, drag takes away: the speed settles near strength / drag, never runs off
    let b = bake("timeline fps=24 frames=0..240\nparticles P from=box area=3,3,3 burst=0:4000 life=99 gravity=0 drag=1 draw=streak\nforce P turbulence strength=2 scale=0.5\n");
    let rms = |f: usize| {
        let f = at(&b, "P", f);
        let v = f.vel.as_ref().unwrap();
        ((0..f.len())
            .map(|i| (0..3).map(|a| (v[a][i] as f64).powi(2)).sum::<f64>())
            .sum::<f64>()
            / f.len() as f64)
            .sqrt()
    };
    let s = [60, 120, 180, 240].map(rms);
    println!("turbulence, rms speed at 2.5, 5, 7.5, 10 s: {s:.3?} m/s");
    assert!(
        s.iter().all(|v| *v > 0.1 && *v < 2.0) && (s[3] / s[1] - 1.0).abs() < 0.25,
        "{s:?}"
    );
}

#[test]
fn hostile_input_is_safe() {
    let ok = [
        "particles P rate=1 life=0.001",
        "particles P burst=0:0 life=1",
        "particles P rate=100000000 life=1000000 max=1000",
        "particles P rate=100 life=1 vel=100000,0,0 drag=100000 spread=180 speed=-100000..100000 steps=100",
        "particles P rate=100 life=9 size=0 opacity=0 glow=10000000 fade=1,1 draw=card flip=1x1",
        "particles P rate=100 life=9 draw=trail trail=1000",
        "particles P rate=100 life=9 draw=streak stretch=1000\nrule P vel = pos/0*1e30*1e30; size = log(-1)+1e38*1e38; color = vec3(1e38)*1e38",
        "particles P rate=100 life=9\nrule P life = -1",
        "particles P rate=100 life=9\nrule P pos = vec3(sqrt(-1), 1/0, 1e38*1e38)",
        "particles P from=box area=0 burst=5000 life=9\nforce P flock radius=1000000 separate=1000000\nforce P attract strength=1000000\nforce P orbit radius=0 speed=1000000\nforce P vortex strength=-1000000 radius=0.0001",
        "particles P rate=100 life=9 frames=-500..-400",
        "particles P rate=100 life=9 warm=600",
        "obj G scale=0,0,0\nmesh c cube\nobj C mesh=c scale=0,0,0\nparticles P from=mesh:C rate=10 life=1",
    ];
    for s in ok {
        let t0 = std::time::Instant::now();
        let b = bake(&format!("timeline fps=24 frames=0..12\n{s}\n"));
        let c = cloud(&b, "P");
        let v = View {
            pos: [0.0, -5.0, 1.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            fwd: [0.0, 1.0, 0.0],
        };
        let mut out = vec![[0f32; 3]; 4 * c.quads_each() * c.peak()];
        for f in [0.0, 3.5, 12.0, 99.0, -4.0] {
            let n = c.quads(f, &v, &mut out, |v| v.pos).unwrap();
            assert!(out[..4 * n].iter().flatten().all(|x| x.is_finite()), "{s}");
        }
        assert!(b.report.particles[0].peak <= c.p.max as usize);
        println!(
            "{:6.0} ms  {}",
            t0.elapsed().as_secs_f64() * 1e3,
            s[..s.len().min(90)].replace('\n', "; ")
        );
    }
    for (s, want) in [
        ("particles P life=1", "nothing is emitted"),
        ("particles P from=hit:Q count=1", "unknown obj 'Q'"),
        ("particles P from=each:P rate=1", "born from itself"),
        (
            "particles P from=box rate=1 burst=x",
            "3:35: expected a number, got 'x'",
        ),
        ("particles P from=blob rate=1", "bad source 'blob'"),
        ("rule P size = 1", "unknown obj 'P'"),
        (
            "particles P rate=1\nrule P size = pos",
            "'size' is a number, this is a vector",
        ),
        (
            "particles P rate=1\nrule P vel *= 0.9",
            "depend on the step length",
        ),
        (
            "particles P rate=1\nforce P gravity",
            "bad force type 'gravity'",
        ),
        ("particles P rate=1 inst=Nope", "unknown obj 'Nope'"),
        (
            "mesh m plane\nobj M mesh=m\nparticles P from=volume:M rate=1",
            "is not closed",
        ),
        (
            "mesh m plane\nobj M mesh=m\nparticles M rate=1",
            "already is something else",
        ),
    ] {
        let e = try_bake(&format!("{s}\n"))
            .err()
            .unwrap_or_else(|| panic!("no error: {s}"));
        assert!(e.contains(want), "{s}\n  -> {e}");
    }
}

#[test]
fn emitters_fill_their_shape() {
    let b = bake("timeline fps=24 frames=0..1\nmesh c cube size=2\nobj C mesh=c pos=5,0,0 rot=0,0,45 scale=1,1,0.5\nparticles M from=mesh:C burst=4000 life=9 gravity=0\nparticles V from=volume:C burst=4000 life=9 gravity=0\nparticles S from=sphere area=2 burst=4000 life=9 gravity=0\nparticles D from=disc area=2 burst=4000 life=9 gravity=0\nparticles L from=line area=3 burst=4000 life=9 gravity=0\nparticles B from=box area=1,2,3 burst=4000 life=9 gravity=0\n");
    let all = |n: &str| {
        let f = at(&b, n, 0);
        (0..f.len()).map(|i| pos(&f, i)).collect::<Vec<_>>()
    };
    let local = |p: &[f64; 3]| {
        let (x, y) = (p[0] - 5.0, p[1]);
        let k = 0.5f64.sqrt();
        [(x + y) * k, (y - x) * k, p[2] * 2.0]
    };
    let top = |p: &[f64; 3]| p.iter().fold(0f64, |a, v| a.max(v.abs()));
    assert!(all("M").iter().all(|p| (top(&local(p)) - 1.0).abs() < 1e-3));
    assert!(all("V").iter().all(|p| top(&local(p)) <= 1.0));
    let inner = all("V").iter().filter(|p| top(&local(p)) < 0.5).count() as f64 / 4000.0;
    assert!((inner - 0.125).abs() < 0.02, "{inner}");
    let r = |p: &[f64; 3]| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
    let half = |n: &str| all(n).iter().filter(|p| r(p) < 1.0).count() as f64 / 4000.0;
    assert!((half("S") - 0.125).abs() < 0.02 && (half("D") - 0.25).abs() < 0.03);
    assert!(all("L").iter().all(|p| p[0].abs() <= 1.5 && p[1] == 0.0));
    assert!(all("B")
        .iter()
        .all(|p| p[0].abs() <= 0.5 && p[1].abs() <= 1.0 && p[2].abs() <= 1.5));
}

#[test]
fn a_moving_emitter_hands_on_its_speed_and_leaves_an_even_line() {
    let b = bake(&format!("{T}clip c\nobj P\ntrack c P.pos linear 0:0,0,0 48:4,0,0\nparticles P rate=240 life=9 gravity=0\nparticles Q from=point rate=240 life=9 gravity=0 inherit=1\n").replace("particles Q", "obj Q\ntrack c Q.pos linear 0:0,0,0 48:4,0,0\nparticles Q"));
    let f = at(&b, "P", 48);
    let gap = (1..f.len())
        .map(|i| f.pos[0][i] - f.pos[0][i - 1])
        .fold((9f32, 0f32), |a, g| (a.0.min(g), a.1.max(g)));
    assert!(
        (gap.0 - 2.0 / 240.0).abs() < 1e-4 && (gap.1 - 2.0 / 240.0).abs() < 1e-4,
        "{gap:?}"
    );
    let q = at(&b, "Q", 48);
    assert!(
        (0..q.len()).all(|i| (q.pos[0][i] - 4.0).abs() < 1e-3),
        "all of them keep up with it"
    );
}

#[test]
fn rules_give_the_same_motion_as_the_lines_they_replace() {
    let b = bake(&format!("{T}particles A burst=0:50 life=5 speed=1 gravity=0 drag=0.5\nforce A turbulence strength=0.8 scale=0.5 speed=0\nparticles B burst=0:50 life=5 speed=1 gravity=0 drag=0.5\nrule B vel += curl(pos*2)*0.8\nparticles C burst=0:1 life=2 gravity=0\nrule C pos = vec3(cos(t), sin(t), age)\n"));
    let (x, y) = (at(&b, "A", 48), at(&b, "B", 48));
    let far = (0..50)
        .flat_map(|i| (0..3).map(move |a| (i, a)))
        .map(|(i, a)| (x.pos[a][i] - y.pos[a][i]).abs())
        .fold(0f32, f32::max);
    assert!(far < 2e-4, "{far}");
    for f in [1, 24, 47] {
        let t = f as f64 / 24.0;
        let p = pos(&at(&b, "C", f), 0);
        let want = [t.cos(), t.sin(), t / 2.0];
        assert!(
            (0..3).all(|i| (p[i] - want[i]).abs() < 1e-5),
            "frame {f}: {p:?} {want:?}"
        );
    }
}

/// Blender 5.3.1's own particle system (Newtonian, RK4, 10 subframes, 25 fps) on the same three cases: x and z of the
/// particle every fifth frame. The limit is what single precision leaves after 750 steps. Its drag field with quadratic_drag=0.8 is the one that is linear in the speed.
#[test]
#[rustfmt::skip]
fn agrees_with_blenders_particles() {
    let ballistic = [[0.6, 1.0038], [1.2, 1.61519], [1.8, 1.83419], [2.4, 1.66079], [3.0, 1.09498], [3.6, 0.13677], [4.2, -1.21383], [4.8, -2.95683], [5.4, -5.09222], [5.99999, -7.62001], [6.59999, -10.54017], [7.19999, -13.85273], [7.79999, -17.55768], [8.4, -21.65502], [9.00002, -26.14474]];
    let drag = [[0.55446, 0.92278], [1.02694, 1.3465], [1.42956, 1.34496], [1.77265, 0.98103], [2.06502, 0.30828], [2.31415, -0.6276], [2.52646, -1.78773], [2.70737, -3.13895], [2.86153, -4.653], [2.9929, -6.3058], [3.10484, -8.07684], [3.20023, -9.94864], [3.28152, -11.90631], [3.35079, -13.93713], [3.40982, -16.0303]];
    let bounce = [[0.2, 1.8038], [0.4, 1.2152], [0.6, 0.2342], [0.8, 0.48016], [1.0, 0.71838], [1.2, 0.56421], [1.4, 0.01764], [1.6, 0.2543], [1.8, 0.12534]];
    let t = "timeline fps=25 frames=0..75\nmesh g plane size=40\nobj G mesh=g\n";
    let cases: [(&str, &str, &[[f64; 2]], f64); 3] = [
        ("ballistic", "particles P burst=0:1 life=9 vel=3,0,6 steps=10\n", &ballistic, 0.5),
        ("drag 0.8/s", "particles P burst=0:1 life=9 vel=3,0,6 drag=0.8 steps=10\n", &drag, 0.5),
        ("bounce 0.6", "body G passive\nobj P pos=0,0,2\nparticles P burst=0:1 life=9 vel=1,0,0 hit=bounce bounce=0.6 friction=0 steps=10\n", &bounce, 5.0),
    ];
    for (name, src, blender, limit) in cases {
        let b = bake(&format!("{t}{src}"));
        let worst = blender.iter().enumerate().map(|(i, w)| {
            let p = pos(&at(&b, "P", 5 * (i + 1)), 0);
            (p[0] - w[0]).hypot(p[2] - w[1]) * 1e3
        }).fold(0.0, f64::max);
        println!("{name}: at most {worst:.3} mm from Blender over {:.1} s [{limit}]", blender.len() as f64 * 0.2);
        assert!(worst < limit, "{name} {worst}");
    }
}

/// Slabs of 20 x 12 x 1 cm dropped while tumbling end up lying flat on the floor, none of them in it.
#[test]
fn copies_settle_flat_on_the_surface() {
    for (hit, floor) in [
        ("stick", "body F passive"),
        ("bounce bounce=0.4", "body F passive"),
        ("slide", "body F passive shape=mesh"),
    ] {
        let b = bake(&format!(
            "timeline fps=30 frames=0..120\nmesh f plane size=9\nobj F mesh=f\n{floor}\nmesh c cube size=1\nobj S mesh=c scale=0.2,0.12,0.01 pos=0,0,-9\nparticles P pos=0,0,1.2 from=box area=3,3,0.4 burst=0:400 life=99 spin=-400..400 vel=0.3,0,-0.5 size=0.6..1.4 draw=inst inst=S align=tumble hit={hit}\n"
        ));
        let c = cloud(&b, "P");
        // lowest and highest corner of every slab
        let span = |f: f64| -> Vec<[f32; 2]> {
            c.instances(f)
                .unwrap()
                .iter()
                .map(|i| {
                    (0..8).fold([f32::MAX, f32::MIN], |s, k| {
                        let q = [k & 1, k >> 1 & 1, k >> 2].map(|v| v as f32 - 0.5);
                        let z = (0..3).map(|j| i.mat[2][j] * q[j]).sum::<f32>() + i.mat[2][3];
                        [s[0].min(z), s[1].max(z)]
                    })
                })
                .collect()
        };
        let mut sunk = 0f32;
        for f in 0..=120 {
            sunk = span(f as f64).iter().fold(sunk, |s, z| s.min(z[0]));
        }
        let end = span(120.0);
        let low = end.iter().fold(0f32, |s, z| s.max(z[0].abs()));
        let flat = end.iter().filter(|z| z[1] - z[0] < 0.0145).count();
        // the way down is a topple: no slab turns flat between two frames
        println!("{hit}: {flat} of 400 flat at the end [400], farthest from the floor {:.2} mm [1], deepest ever {:.2} mm [1]", low * 1e3, -sunk * 1e3);
        assert!(flat == 400 && low < 1e-3 && sunk > -1e-3, "{hit}");
    }
}
