//! Rigid bodies against closed-form answers. `dt` = 1 / (fps * substeps).
mod common;
use common::*;

const G: f64 = 9.81;

#[test]
fn free_fall() {
    // dt 1/240 s, 1 s of fall: 0.1 mm
    let s = sim("timeline fps=24 frames=0..24\nmesh b sphere r=0.1\nobj B mesh=b pos=0,0,10\nbody B damping=0,0 vel=1,0,0\n");
    for f in [6.0f32, 12.0, 24.0] {
        let t = f as f64 / 24.0;
        let p = s.pos("B", f);
        let e = (p[2] - (10.0 - 0.5 * G * t * t)).abs();
        println!("free fall t={t}: error {:.6} mm", e * 1e3);
        assert!(e < 1e-4 && (p[0] - t).abs() < 1e-5, "{p:?}");
    }
}

#[test]
fn bounce_height() {
    for e in [0.3f64, 0.7, 0.9] {
        // dt 1/2400 s; apex e² h: 2 %
        let s = sim(&format!("timeline fps=240 frames=0..260\nphysics substeps=10\nmesh b sphere r=0.1\nmesh f cube size=1\nobj B mesh=b pos=0,0,1.1\nobj F mesh=f pos=0,0,-0.5 scale=4,4,1\nbody F passive\nbody B bounce={e} damping=0,0\n"));
        let z: Vec<f64> = (0..=260).map(|f| s.pos("B", f as f32)[2] - 0.1).collect();
        let land = (1..z.len()).find(|&i| z[i] > z[i - 1]).unwrap();
        let top = (land..z.len() - 1).find(|&i| z[i] > z[i + 1]).unwrap();
        let err = z[top] / (e * e) - 1.0;
        println!(
            "bounce e={e}: apex {:.4} m, e²h {:.4} m, {:+.2} %",
            z[top],
            e * e,
            err * 100.0
        );
        assert!(err.abs() < 0.02, "e={e}: {}", z[top]);
    }
}

#[test]
fn slope_sticks_or_slides() {
    let th = 25f64;
    let tan = th.to_radians().tan();
    // the box sits on the slope: its centre is half its height along the slope's normal
    let run = |mu: f64| {
        let (sn, cs) = th.to_radians().sin_cos();
        let (x, z) = (sn * 0.1, cs * 0.1);
        sim(&format!("timeline fps=24 frames=0..24\nmesh c cube size=1\nobj S mesh=c scale=20,4,1 rot=0,{th},0 pos={},0,{}\nobj B mesh=c scale=0.2 rot=0,{th},0 pos={x},0,{z}\nbody S passive friction={mu}\nbody B friction={mu} damping=0,0\n", -sn * 0.5, -cs * 0.5))
    };
    let far = |s: &Sim| {
        let (a, b) = (s.pos("B", 0.0), s.pos("B", 24.0));
        ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    // 5 % above the friction angle's coefficient: sticks (under 1 mm in 1 s); 10 % below and lower: slides at
    // g (sin - mu cos), 2 %
    let d = far(&run(tan * 1.05));
    println!("slope 25°, mu = 1.05 tan: moved {:.4} mm", d * 1e3);
    assert!(d < 1e-3, "crept {d}");
    for k in [0.9, 0.5, 0.0] {
        let mu = tan * k;
        let want = 0.5 * G * (th.to_radians().sin() - mu * th.to_radians().cos());
        let d = far(&run(mu));
        println!(
            "slope 25°, mu = {k} tan: slid {d:.4} m, expected {want:.4} m, {:+.2} %",
            (d / want - 1.0) * 100.0
        );
        assert!((d / want - 1.0).abs() < 0.02, "{d} {want}");
    }
}

#[test]
fn pendulum_period() {
    // 10° swing on a 1 m ball joint, dt 1/960 s: 0.5 %
    let (l, r, a) = (1.0f64, 0.02f64, 10f64.to_radians());
    let s = sim(&format!("timeline fps=96 frames=0..960\nmesh b sphere r={r}\nobj B mesh=b pos={},0,{}\nbody B damping=0,0\njoint B ball at=0,0,0\n", l * a.sin(), -l * a.cos()));
    let x: Vec<f64> = (0..=960).map(|f| s.pos("B", f as f32)[0]).collect();
    let cross: Vec<f64> = (1..x.len())
        .filter(|&i| x[i - 1] > 0.0 && x[i] <= 0.0)
        .map(|i| (i - 1) as f64 + x[i - 1] / (x[i - 1] - x[i]))
        .collect();
    let t = (cross.last().unwrap() - cross[0]) / (cross.len() - 1) as f64 / 96.0;
    let want =
        std::f64::consts::TAU * ((l * l + 0.4 * r * r) / (G * l)).sqrt() * (1.0 + a * a / 16.0);
    let top = x[800..].iter().fold(0f64, |m, v| m.max(v.abs())) / x[0];
    println!(
        "pendulum: period {t:.5} s, expected {want:.5} s, {:+.3} %; swing kept {:.4}",
        (t / want - 1.0) * 100.0,
        top
    );
    assert!((t / want - 1.0).abs() < 0.005, "{t} {want}");
    assert!((top - 1.0).abs() < 0.02, "amplitude {top}");
}

#[test]
fn two_body_collision() {
    // 1 kg at 2 m/s into 3 kg at rest, elastic and half elastic: momentum 0.1 %, speeds 1 %
    for e in [1.0f64, 0.5] {
        let s = sim(&format!("timeline fps=24 frames=0..24\nphysics gravity=0,0,0\nmesh b sphere r=0.1\nobj A mesh=b pos=-0.5,0,0\nobj B mesh=b\nbody A mass=1 vel=2,0,0 bounce={e} friction=0 damping=0,0\nbody B mass=3 bounce={e} friction=0 damping=0,0\n"));
        let v = |n: &str| (s.pos(n, 24.0)[0] - s.pos(n, 18.0)[0]) * 4.0;
        let (a, b) = (v("A"), v("B"));
        let (wa, wb) = ((1.0 - 3.0 * e) * 2.0 / 4.0, (1.0 + e) * 2.0 / 4.0);
        println!(
            "collision e={e}: v = {a:.4}, {b:.4} (expected {wa}, {wb}); momentum {:.5} of 2",
            a + 3.0 * b
        );
        assert!((a + 3.0 * b - 2.0).abs() < 2e-3);
        assert!((a - wa).abs() < 0.02 && (b - wb).abs() < 0.02);
    }
}

#[test]
fn stack_of_ten_stands() {
    let mut t = String::from("timeline fps=24 frames=0..240\nmesh c cube size=0.2\nmesh f plane size=4\nobj F mesh=f\nbody F passive\n");
    for i in 0..10 {
        t += &format!(
            "obj B{i} mesh=c pos=0,0,{}\nbody B{i}\n",
            0.1 + 0.2 * i as f64
        );
    }
    let s = sim(&t);
    let mut worst = 0f64;
    for i in 0..10 {
        let p = s.pos(&format!("B{i}"), 240.0);
        let d = ((p[0] * p[0] + p[1] * p[1]).sqrt()).max((p[2] - 0.1 - 0.2 * i as f64).abs());
        worst = worst.max(d);
    }
    println!("stack: largest shift after 10 s {:.4} mm, overlap {:.4} mm at rest, {:.4} mm at worst; {:.2} ms/frame; top rests from {:?}", worst * 1e3, s.rep.rest_depth * 1e3, s.rep.depth * 1e3, s.ms[0] / 240.0, s.rep.bodies.last().unwrap().rest);
    assert!(worst < 2e-3, "moved {worst}");
    assert!(s.rep.rest_depth < 1e-3 && s.rep.depth < 1e-3);
    assert!(s
        .rep
        .bodies
        .iter()
        .filter(|b| b.kind == "active")
        .all(|b| b.rest.is_some()));
}

#[test]
fn fast_ball_does_not_tunnel() {
    // 1 cm ball at 100 m/s: a 5 mm box and a sheet with no thickness, head-on and at a slant
    for wall in [
        "mesh w cube size=1\nobj W mesh=w scale=0.005,2,2",
        "mesh w plane size=2\nobj W mesh=w rot=0,90,0",
    ] {
        for vy in [0, 40] {
            let s = sim(&format!("timeline fps=24 frames=0..24\nphysics gravity=0,0,0\n{wall}\nmesh b sphere r=0.005\nobj B mesh=b pos=-1,{},0\nbody W passive\nbody B vel=100,{vy},0 damping=0,0\n", -(vy as f64) / 100.0));
            let far = (0..=24)
                .map(|f| s.pos("B", f as f32)[0])
                .fold(f64::MIN, f64::max);
            println!(
                "tunnel vy={vy}: furthest x {far:.4}, end {:?}",
                s.pos("B", 24.0)
            );
            assert!(far < 0.0, "went through: {far}");
        }
    }
}

#[test]
fn scale_pivot_parent_and_shared_mesh() {
    let z = |s: &Sim, n: &str| {
        s.verts(n, s.end())
            .iter()
            .fold(f64::MAX, |m, v| m.min(v[2]))
    };
    let s = sim("timeline fps=24 frames=0..72\nmesh c cube size=1\nmesh f plane size=20\nobj F mesh=f\nbody F passive\n\
        obj Flat mesh=c pos=0,0,1 scale=1,2,0.5\nbody Flat\n\
        obj Tall mesh=c pos=3,0,2 scale=1,1,2\nbody Tall\n\
        obj Pivot pos=6,0,1\nobj Shell mesh=c parent=Pivot pos=0.3,0.2,0.7 rot=0,0,30 scale=0.5,1,0.4\nbody Pivot\n\
        obj Rig pos=0,5,3 rot=0,0,45 scale=2\nobj Kid mesh=c parent=Rig pos=0,0,-1 scale=0.25\nbody Kid\n\
        obj Odd pos=5,5,0 scale=1,1,3\nobj Kid2 mesh=c parent=Odd pos=0,0,0.5 scale=0.5,0.5,0.2\nbody Kid2 spin=0,90,0\n");
    for n in ["Flat", "Tall", "Shell", "Kid", "Kid2"] {
        let lo = z(&s, n);
        println!("{n}: lowest vertex at rest {:.4} mm", lo * 1e3);
        assert!(lo.abs() < 1e-3, "{n} {lo}");
    }
    let o = |n: &str| s.scene.object(s.id(n)).unwrap();
    assert!((s.pos("Flat", 72.0)[2] - 0.25).abs() < 1e-3);
    assert!((s.pos("Tall", 72.0)[2] - 1.0).abs() < 1e-3);
    // the pivot stays where the shape was built round it: 0.2 below it at rest
    assert_eq!(o("Kid").parent, Some(s.id("Rig")));
    assert_eq!(o("Kid2").parent, None);
    assert_eq!(s.rep.notes.len(), 1, "{:?}", s.rep.notes);
    // the start pose is the scene's own
    let w = s.world("Kid2", 0.0);
    assert!(
        (w[2][3] - 1.5).abs() < 1e-5 && (w[2][2] - 0.6).abs() < 1e-5,
        "{w:?}"
    );
}

#[test]
fn animated_pushes_and_release_keeps_speed() {
    let s = sim("timeline fps=24 frames=0..48\nmesh c cube size=1\nmesh f plane size=40\nobj F mesh=f\nbody F passive friction=0\n\
        obj Ram mesh=c pos=-3,0,0.5\nclip a\ntrack a Ram.pos linear 0:-3,0,0.5 24:-1,0,0.5\nbody Ram animated\n\
        obj Box mesh=c pos=-1.5,0,0.5\nbody Box friction=0 damping=0,0\n\
        obj Ball mesh=c pos=0,9,5\ntrack a Ball.pos linear 0:0,9,5 12:1,9,5\nbody Ball start=12 damping=0,0\n");
    let b = s.pos("Box", 48.0);
    println!(
        "pushed box at x={:.4}; released ball at {:?}",
        b[0],
        s.pos("Ball", 24.0)
    );
    assert!(b[0] > 0.0, "the ram pushed the box to {b:?}");
    // the ball leaves at 2 m/s after frame 12
    let p = s.pos("Ball", 24.0);
    assert!(
        (p[0] - 2.0).abs() < 1e-3 && (p[2] - (5.0 - 0.5 * G * 0.25)).abs() < 2e-3,
        "{p:?}"
    );
    assert!((s.pos("Ball", 6.0)[0] - 0.5).abs() < 1e-5);
}

/// `at=` and `axis=` of a joint are places and directions of the world where the bodies start, also when the body is moved and
/// turned: this one swings round the world's x axis through `at`, half a metre from its middle.
#[test]
fn a_joint_is_given_in_the_world() {
    let s = sim("timeline fps=24 frames=0..48\nmesh c cube size=1\n\
        obj Arm mesh=c pos=2,0,1 rot=0,0,90 scale=0.2\nbody Arm active damping=0,0\njoint Arm hinge at=2,0.5,1 axis=1,0,0\n");
    let mut low = 1.0f64;
    for f in 0..=48 {
        let p = s.pos("Arm", f as f32).map(f64::from);
        let far = (p[1] - 0.5).hypot(p[2] - 1.0);
        assert!((p[0] - 2.0).abs() < 2e-3 && (far - 0.5).abs() < 3e-3, "frame {f}: {p:?}");
        low = low.min(p[2]);
    }
    assert!(low < 0.6, "it swings: {low}");
}

#[test]
fn joints_hold() {
    let s = sim("timeline fps=24 frames=0..96\nmesh c cube size=1\n\
        obj Post mesh=c pos=0,0,0 scale=0.1,0.1,2\nbody Post passive\n\
        obj Door mesh=c pos=0.5,0,0 scale=0.9,0.05,1.8\nbody Door spin=0,0,200 vel=0,1.7,0 damping=0,0\njoint Door hinge to=Post at=0.05,0,0 limits=-90..90\n\
        obj Car mesh=c pos=0,5,0 scale=0.2\nbody Car vel=1,0,0\njoint Car slider axis=1,0,0 limits=0..0.5\n\
        obj Bob mesh=c pos=0,9,0 scale=0.2\nbody Bob mass=1 damping=1,1\njoint Bob spring at2=0,9,1 length=1 stiffness=100 damping=2\n\
        obj Glued mesh=c pos=0,12,0 scale=0.2\nbody Glued\njoint Glued fixed\n");
    for f in 0..=96 {
        let w = s.world("Door", f as f32);
        let a = w[1][0].atan2(w[0][0]).to_degrees();
        let hinge = [
            w[0][3] - 0.45 * w[0][0] / 0.9,
            w[1][3] - 0.45 * w[1][0] / 0.9,
        ];
        assert!(
            (hinge[0] - 0.05).abs() < 2e-3 && hinge[1].abs() < 2e-3,
            "frame {f}: hinge at {hinge:?}"
        );
        assert!(a.abs() < 92.0, "frame {f}: {a}");
        let c = s.pos("Car", f as f32);
        assert!(
            c[0] < 0.505 && c[0] > -0.005 && (c[1] - 5.0).abs() < 1e-3 && c[2].abs() < 1e-3,
            "{c:?}"
        );
        assert!((s.pos("Glued", f as f32)[2]).abs() < 1e-3);
    }
    let z = s.pos("Bob", 96.0)[2];
    println!("spring: rests at {z:.5} (expected {:.5})", -G / 100.0);
    assert!((z + G / 100.0).abs() < 1e-3, "{z}");
}

#[test]
fn every_shape_rests_on_the_floor() {
    for (shape, h) in [
        ("box", 0.1),
        ("sphere", 0.1),
        ("cylinder", 0.1),
        ("capsule", 0.1),
        ("hull", 0.1),
        ("mesh", 0.1),
        ("auto", 0.1),
    ] {
        let m = if matches!(shape, "sphere" | "capsule") {
            "sphere r=0.1"
        } else {
            "cylinder r=0.1 depth=0.2"
        };
        let s = sim(&format!("timeline fps=24 frames=0..48\nmesh c {m}\nmesh f plane size=4\nobj F mesh=f\nbody F passive\nobj B mesh=c pos=0,0,0.4\nbody B shape={shape}\n"));
        let p = s.pos("B", 48.0);
        println!("{shape}: rests at {:.5}", p[2]);
        assert!((p[2] - h).abs() < 1.5e-3, "{shape}: {p:?}");
    }
}

#[test]
fn seeking_equals_playing_and_bytes_repeat() {
    let src = |end: i32| {
        format!("timeline fps=24 frames=0..{end}\nmesh c cube size=0.2\nmesh f plane size=4\nobj F mesh=f\nbody F passive\nobj A mesh=c pos=0,0,0.5 rot=20,30,0\nobj B mesh=c pos=0.05,0,0.9 rot=0,10,50\nobj C mesh=c pos=0,0.05,1.4\nbody A bounce=0.3\nbody B\nbody C\n")
    };
    let (a, b) = (sim(&src(60)), sim(&src(30)));
    for n in ["A", "B", "C"] {
        for f in 0..=30 {
            assert_eq!(a.pos(n, f as f32), b.pos(n, f as f32), "{n} frame {f}");
        }
    }
    // two runs into two caches: the same key and the same bytes; the third run is read back and is the same scene
    let s = kiln_lang::parse(&format!("kiln 1\nscene t\n{}", src(60))).unwrap();
    let root = std::env::temp_dir().join(format!("kiln-phys-{}", std::process::id()));
    let mut out = vec![];
    for d in ["a", "b", "a"] {
        let dir = root.join(d);
        std::fs::create_dir_all(&dir).unwrap();
        let k = kiln_io::phys::bake(
            &s,
            &mut kiln_io::glb::Assets::new(&dir),
            kiln_io::phys::Cache::Use,
        )
        .unwrap();
        let f = kiln_io::phys::cache_dir(&dir).join(format!("{}.bin", k.key));
        out.push((
            k.key.clone(),
            std::fs::read(f).unwrap(),
            k.cached,
            k.scene,
            k.report,
        ));
    }
    std::fs::remove_dir_all(&root).unwrap();
    assert!(!out[0].2 && !out[1].2 && out[2].2);
    assert!(out[0].0 == out[1].0 && out[0].1 == out[1].1);
    assert!(out[0].3 == out[2].3 && out[0].4 == out[2].4);
    println!("cache: {} bytes, key {}", out[0].1.len(), out[0].0);
}

#[test]
fn errors_say_what_to_do() {
    let e = |src: &str| match try_sim(src) {
        Err(e) => e,
        Ok(_) => panic!("no error: {src}"),
    };
    let t = e("obj A\nbody A\n");
    assert!(t.contains("'A' has no visible mesh"), "{t}");
    let t = e("mesh c cube\nobj P scale=1,1,3\nobj A mesh=c parent=P rot=30,0,0\nbody A\n");
    assert!(t.contains("sheared"), "{t}");
    let t = e("mesh c plane\nobj A mesh=c\ncloth A pin=top\n");
    assert!(t.contains("flat in that direction"), "{t}");
}
