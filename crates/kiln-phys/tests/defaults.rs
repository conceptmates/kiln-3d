//! What a scene gets without asking: ground under what falls, open things that stay open, a cloth that hangs already.
mod common;
use common::sim;

fn z(s: &common::Sim, name: &str, f: f32) -> f64 {
    s.world(name, f)[2][3]
}

/// Lowest point of a cloth.
fn low(s: &common::Sim, name: &str, f: f32) -> f64 {
    let v = s.verts(name, f);
    v.iter().map(|p| p[2]).fold(f64::MAX, f64::min)
}

#[test]
fn the_largest_flat_thing_below_holds_what_falls() {
    let head = "timeline fps=24 frames=0..48\nmesh b sphere r=0.1\nmesh f plane size=4\nmesh t plane size=1\n\
                mesh far plane size=20\nobj Ball mesh=b pos=0,0,1\nobj Floor mesh=f\nobj Tile mesh=t pos=0,0,0.002\n\
                obj Far mesh=far pos=30,0,0\nbody Ball active\n";
    let s = sim(head);
    assert!(
        (z(&s, "Ball", 48.0) - 0.1).abs() < 5e-3,
        "{}",
        z(&s, "Ball", 48.0)
    );
    let told = s.rep.notes.join("\n");
    assert!(told.contains("Floor holds Ball up"), "{told}");
    // a body below is taken as it is meant, and nothing is added
    let s = sim(&format!(
        "{head}obj Low mesh=f pos=0,0,-1\nbody Low passive\n"
    ));
    assert!(
        (z(&s, "Ball", 48.0) + 0.9).abs() < 5e-3,
        "{}",
        z(&s, "Ball", 48.0)
    );
    assert!(!s.rep.notes.join("\n").contains("holds"));
    // a wall is not flat ground
    let s = sim("timeline fps=24 frames=0..24\nmesh b sphere r=0.1\nmesh w cube size=1\nobj Ball mesh=b pos=0,0,3\n\
                 obj Block mesh=w\nbody Ball active\n");
    assert!(z(&s, "Ball", 24.0) < 0.0);
}

#[test]
fn a_ring_falls_over_a_peg() {
    let s = sim("timeline fps=24 frames=0..48\nmesh r torus r=0.4 minor=0.08\nmesh p cylinder r=0.08 depth=0.8\n\
                 mesh f plane size=4\nobj Ring mesh=r pos=0,0,1.2\nobj Peg mesh=p pos=0,0,0.4\nobj Floor mesh=f\n\
                 body Ring active\nbody Peg passive\nbody Floor passive\n");
    // closed by its hull it would lie on the peg, at 0.88
    assert!(
        (z(&s, "Ring", 48.0) - 0.08).abs() < 0.02,
        "{}",
        z(&s, "Ring", 48.0)
    );
}

#[test]
fn a_cloth_settles_before_the_film_and_bodies_wait() {
    let src = "timeline fps=24 frames=1..24\nmesh p plane size=1\nmesh b sphere r=0.1\nmesh f plane size=6\n\
               obj Flag mesh=p pos=0,0,2 rot=90,0,0\nobj Ball mesh=b pos=2,0,1\nobj Floor mesh=f\n\
               cloth Flag cotton pin=top detail=0.1\nbody Ball active\nbody Floor passive\n";
    let s = sim(src);
    assert_eq!(s.rep.frames, [-35, 24]);
    assert!(
        s.rep.notes.join("\n").contains("settles"),
        "{:?}",
        s.rep.notes
    );
    assert!(
        (z(&s, "Ball", 1.0) - 1.0).abs() < 1e-3,
        "{}",
        z(&s, "Ball", 1.0)
    );
    assert!(z(&s, "Ball", 13.0) < 0.2);
    // a cloth without a pin is let go when the film begins, also beside one that settles
    let throw = "mesh q plane size=0.5\nobj Throw mesh=q pos=-2,0,1\ncloth Throw silk detail=0.1\n";
    let s = sim(&format!("{src}{throw}"));
    let at = |s: &common::Sim, f: i32| low(s, "Throw", f as f32);
    assert!(
        (at(&s, 1) - 1.0).abs() < 1e-3 && at(&s, 24) < 0.2,
        "{} {}",
        at(&s, 1),
        at(&s, 24)
    );
    let told = s.rep.notes.join("\n");
    assert!(
        told.contains("Flag: settles from frame -35") && told.contains("Throw: falls from frame 1"),
        "{told}"
    );
    // alone in a film it begins with it; in a single picture it lies there
    let floor = "mesh f plane size=6\nobj Floor mesh=f\nbody Floor passive\n";
    let s = sim(&format!("timeline fps=24 frames=1..24\n{floor}{throw}"));
    assert_eq!(s.rep.frames, [1, 24]);
    let s = sim(&format!("timeline fps=24 frames=1..1\n{floor}{throw}"));
    assert_eq!(s.rep.frames, [-35, 1]);
    assert!(at(&s, 1) < 0.05, "{}", at(&s, 1));
    // said by hand, it is as said
    let s = sim(&format!("{src}physics frames=1..24\n"));
    assert_eq!(s.rep.frames, [1, 24]);
}

#[test]
fn a_cloth_without_a_pin_says_what_it_misses() {
    let head = "timeline fps=24 frames=1..3\nmesh p plane size=1\nmesh b sphere r=0.3\nmesh f plane size=6\n\
                obj Throw mesh=p pos=0,0,1\ncloth Throw cotton detail=0.2{pin}\n";
    let told_with = |pin: &str, rest: &str| {
        let n = sim(&format!("{}{rest}", head.replace("{pin}", pin)))
            .rep
            .notes;
        let v: Vec<String> = n.into_iter().filter(|l| l.starts_with("! ")).collect();
        v.join("\n")
    };
    let told = |rest: &str| told_with("", rest);
    let ball = "obj Ball mesh=b pos=0,0,0.3\nobj Floor mesh=f\n";
    let t = told(ball);
    assert!(
        t.contains("Throw falls through Ball") && t.contains("`body Ball passive shape=mesh`"),
        "{t}"
    );
    let t = told("");
    assert!(
        t.contains("no pin and no body below") && t.contains("`cloth Throw pin=corners`"),
        "{t}"
    );
    // each line does it, and what is meant is left alone
    assert_eq!(told(&format!("{ball}body Ball passive shape=mesh\n")), "");
    assert_eq!(told_with(" pin=corners", ""), "");
    assert_eq!(
        told("obj Floor mesh=f\n"),
        "",
        "the floor holds it by itself"
    );
    assert_eq!(told("physics wind=4,0,0\n"), "", "blown away on purpose");
    assert_eq!(told("mesh r cube size=5\nobj Room mesh=r pos=0,0,2.4\nobj Floor mesh=f\nbody Floor passive\n"), "", "a room around it");
}
