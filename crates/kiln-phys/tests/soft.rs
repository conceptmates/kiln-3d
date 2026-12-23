//! `body X soft`: it falls, gives, comes back, keeps its volume, and what lies on it presses it.
mod common;
use common::sim;
use kiln_ir::*;

/// Lowest, highest z and widest x of an object's points at frame `f` (the object itself does not turn).
fn span(s: &common::Sim, name: &str, f: f32) -> [f64; 3] {
    let o = s.scene.object(s.id(name)).unwrap();
    let ObjKind::Mesh(mi) = &o.kind else { panic!() };
    let MeshSrc::Inline(d) = &s.scene.mesh(mi.mesh).unwrap().src else {
        panic!()
    };
    let w = kiln_io::extras::sample(s.track(name, Prop::Morph), f);
    let m = s.world(name, f);
    let mut r = [f64::MAX, f64::MIN, 0.0f64];
    for p in &d.prims {
        for (i, x) in p.positions.iter().enumerate() {
            let mut q = x.map(f64::from);
            for (t, w) in p.targets.iter().zip(&w).filter(|t| *t.1 != 0.0) {
                (0..3).for_each(|k| q[k] += f64::from(t.positions[i][k] * w));
            }
            let q = math::mat4_point(&m, q);
            r = [r[0].min(q[2]), r[1].max(q[2]), r[2].max(q[0].abs())];
        }
    }
    r
}

#[test]
fn jelly_falls_squashes_and_comes_back() {
    let jelly = |stiff: u32| {
        sim(&format!(
            "timeline fps=24 frames=0..60\nmesh c cube size=0.2\nmesh p plane size=4\n\
             obj Jelly mesh=c pos=0,0,0.5\nobj Floor mesh=p\nbody Floor passive\n\
             body Jelly soft stiffness={stiff} density=1000 detail=0.04\n"
        ))
    };
    let s = jelly(6000);
    let r = &s.rep.softs[0];
    assert!((r.mass - 8.0).abs() < 0.01, "{r:?}");
    // 0.4 m of fall: 0.286 s, frame 7
    assert!((6..=9).contains(&r.contact.unwrap()), "{r:?}");
    let v: Vec<[f64; 3]> = (0..=60).map(|f| span(&s, "Jelly", f as f32)).collect();
    let low = v.iter().map(|x| x[1] - x[0]).fold(1.0, f64::min);
    let wide = v.iter().map(|x| x[2]).fold(0.0, f64::max);
    assert!(low < 0.185 && wide > 0.104, "squash {low} {wide}");
    // its own weight presses it: rho g h² / 2E = 0.033 m if it could slide out freely below, less as it sticks there
    let end = v[60];
    let sag = 0.2 - (end[1] - end[0]);
    assert!(
        (0.006..0.033).contains(&sag) && end[0].abs() < 2e-3,
        "{end:?}"
    );
    // five times as stiff, a fifth of that
    let firm = span(&jelly(30_000), "Jelly", 60.0);
    let less = 0.2 - (firm[1] - firm[0]);
    // on the floor, not in it: it falls faster here than the gap to the floor is wide
    assert!(firm[0].abs() < 2e-3, "{firm:?}");
    assert!((0.1..0.35).contains(&(less / sag)), "{less} {sag}");
    assert!(
        (r.volume[1] - 1.0).abs() < 0.02 && r.volume[0] > 0.9,
        "{r:?}"
    );
    assert!(r.depth < 4e-3 && r.speed < 0.05, "{r:?}");
}

#[test]
fn a_ball_sinks_into_a_cushion_and_stays_on_it() {
    let scene = |stiff: u32| {
        sim(&format!(
            "timeline fps=24 frames=0..72\nmesh c cube size=1\nmesh b sphere r=0.1\nmesh p plane size=4\n\
             obj Pad mesh=c pos=0,0,0.1 scale=0.6,0.6,0.2\nobj Ball mesh=b pos=0,0,0.5\nobj Floor mesh=p\n\
             body Floor passive\nbody Pad soft stiffness={stiff} density=60 detail=0.06\nbody Ball active mass=4\n"
        ))
    };
    let deep = |s: &common::Sim| 0.3 - s.pos("Ball", 72.0)[2];
    let (soft, firm) = (scene(15_000), scene(150_000));
    let (a, b) = (deep(&soft), deep(&firm));
    assert!(
        (0.006..0.12).contains(&a) && b < a * 0.5 && b > -0.002,
        "{a} {b}"
    );
    // dropped on the middle, it stays there: no side is pushed more than another
    for s in [&soft, &firm] {
        let p = s.pos("Ball", 72.0);
        assert!(p[0].hypot(p[1]) < 0.06, "{p:?}");
        let ball = s.rep.bodies.iter().find(|b| b.name == "Ball").unwrap();
        assert!((5..=8).contains(&ball.contact.unwrap()), "{ball:?}");
    }
    assert!(soft.rep.softs[0].depth < 0.01, "{:?}", soft.rep.softs);
    assert!(
        soft.rep
            .bodies
            .iter()
            .find(|b| b.name == "Ball")
            .unwrap()
            .speed
            < 0.05
    );
}

#[test]
fn a_ring_rolls_and_nothing_is_lost_in_the_air() {
    // free fall: the centre follows the parabola, the spin turns it and does not swell it
    let s = sim("timeline fps=24 frames=0..12\nmesh t cylinder r=0.3 depth=0.15\nobj Tyre mesh=t pos=0,0,3 rot=90,0,0\n\
                 body Tyre soft stiffness=500000 density=1100 spin=0,180,0 vel=1,0,0\n");
    let z = span(&s, "Tyre", 12.0);
    let fall = 3.0 - 0.5 * 9.81 * 0.25;
    assert!(((z[0] + z[1]) / 2.0 - fall).abs() < 0.02, "{z:?} {fall}");
    assert!((z[1] - z[0] - 0.6).abs() < 0.015, "{z:?}");
    let r = &s.rep.softs[0];
    assert!(
        r.contact.is_none() && (r.volume[1] - 1.0).abs() < 0.01,
        "{r:?}"
    );
}

#[test]
fn the_line_says_what_does_not_fit() {
    let e = common::try_sim("mesh c cube\nobj A mesh=c\nbody A active stiffness=5\n")
        .err()
        .unwrap();
    assert!(
        e.contains("'stiffness' has no effect on a body that is active"),
        "{e}"
    );
    let src = "kiln 1\nscene s\nmesh c cube\nobj A mesh=c\nbody A soft damping=0.1,0.3 stiffness=8000 detail=0.05\n";
    let s = kiln_lang::parse(src).unwrap();
    assert!(kiln_lang::print(&s).contains("body A soft damping=0.1,0.3 stiffness=8000 detail=0.05"));
}
