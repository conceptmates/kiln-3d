//! The shot solver on scenes with known numbers and on many random ones.
use kiln_io::{glb::Assets, shots};
use kiln_ir::{ObjKind, Scene};

fn scene(body: &str) -> Scene {
    kiln_lang::parse(&format!("kiln 1\nscene t\ntimeline fps=24 frames=0..10\nrender res=1280x720\n{body}")).unwrap()
}
const MAN: &str = "mesh body cube size=1\nmesh floor plane size=40\nobj Floor mesh=floor\nobj Man mesh=body pos=0,0,0.9 scale=0.5,0.3,1.8\n";

fn one(s: &Scene) -> shots::Solved {
    shots::solve(s, &mut Assets::new(".")).unwrap().remove(0)
}

#[test]
fn sizes_fill_what_they_say_and_get_closer() {
    let mut last = f64::MAX;
    for size in kiln_ir::shot::Size::ALL {
        let r = one(&scene(&format!("{MAN}cam C shot={} of=Man side=front lens=50", size.name())));
        let want = size.figure()[1];
        assert!((r.fill[1] - want).abs() < 0.02 || (r.fill[0] - 0.9).abs() < 0.03, "{}: {:?}", size.name(), r.fill);
        let far = (r.pos[0].powi(2) + r.pos[1].powi(2)).sqrt();
        assert!(far < last && r.pos[1] < 0.0, "{}: {far} after {last}, {:?}", size.name(), r.pos);
        assert!(r.visible > 0.95 && r.moved == [0.0; 2], "{}: {r:?}", size.name());
        last = far;
    }
}

#[test]
fn sides_angles_and_lens() {
    let at = |k: &str| one(&scene(&format!("{MAN}cam C shot=full of=Man {k}")));
    assert!(at("side=left").pos[0] > 1.0 && at("side=right").pos[0] < -1.0 && at("side=back").pos[1] > 1.0);
    assert!(at("side=front angle=high").pos[2] > at("side=front").pos[2] + 1.0);
    let top = at("side=front angle=top");
    assert!(top.pos[2] > 2.0 && top.pos[0].hypot(top.pos[1]) < 0.4, "{top:?}");
    let (a, b) = (at("side=front lens=35").pos[1], at("side=front lens=70").pos[1]);
    assert!((b / a - 2.0).abs() < 0.12, "{a} {b}");
    // looking to its side it has room in front: from its left it looks to the left of the picture
    let l = at("side=left");
    assert!(l.edges[0] + l.edges[1] > 0.3, "{:?}", l.edges);
    assert!(at("side=left place=center").edges.iter().take(2).sum::<f64>().abs() < 0.02);
}

#[test]
fn a_wall_makes_it_move() {
    let wall = "obj Wall mesh=body pos=0,-1.2,1.5 scale=1.6,0.1,3\n";
    let r = one(&scene(&format!("{MAN}{wall}cam C shot=full of=Man side=front")));
    assert!(r.moved != [0.0; 2] && r.visible > 0.9, "{r:?}");
}

#[test]
fn a_house_and_its_roof_are_seen_as_the_house_looks() {
    // the middle of the roof is a hair beside the one of the house: that says nothing about the side to look from
    for (off, turn) in [("0,0", 0.0f64), ("0.0001,-0.0002", 0.0), ("0,0", 30.0)] {
        let r = one(&scene(&format!(
            "mesh body cube size=1\nobj House mesh=body pos=0,0,1.5 scale=5,4,3 rot=0,0,{turn}\nobj Top mesh=body pos={off},4 scale=4,4,2 rot=0,0,45\n\
             cam C shot=full of=House,Top side=front"
        )));
        let is = r.pos[0].atan2(-r.pos[1]).to_degrees();
        assert!((is - turn).abs() < 3.0, "{off} {turn}: {is} {r:?}");
    }
}

#[test]
fn two_and_over_the_shoulder() {
    let two = "obj Fox mesh=body pos=1.6,0,0.9 scale=0.5,0.3,1.8\n";
    let r = one(&scene(&format!("{MAN}{two}cam C shot=two_shot of=Man/Fox side=front")));
    assert!(r.edges[0] < -0.4 && r.edges[1] > 0.4 && r.visible > 0.95, "{r:?}");
    let r = one(&scene(&format!("{MAN}{two}cam C shot=over_shoulder of=Man over=Fox")));
    assert!(r.pos[0] > 1.8 && r.visible > 0.6, "{r:?}");
    // on either side: the one in front takes about a quarter of the picture, from the edge, and does not hide the other
    for (side, lens) in [(25, 50.0), (-25, 50.0), (25, 35.0), (-25, 85.0)] {
        let r = one(&scene(&format!("{MAN}{two}cam C shot=over_shoulder of=Man over=Fox side={side} lens={lens}")));
        let m = kiln_ir::math::quat_to_mat3(r.quat);
        let to = |k: usize, d: [f64; 3]| (0..3).map(|i| m[i][k] * d[i]).sum::<f64>();
        let xs: Vec<f64> = (0..8)
            .map(|c| [1.6 + 0.25 * f64::from(c % 2 * 2 - 1), 0.15 * f64::from(c / 2 % 2 * 2 - 1), 1.7])
            .map(|p| std::array::from_fn(|i| p[i] - r.pos[i]))
            .filter(|d| to(2, *d) < 0.0)
            .map(|d| to(0, d) / -to(2, d) / (18.0 / lens))
            .collect();
        let (lo, hi) = xs.iter().fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        let inner = if lo + hi < 0.0 { -hi } else { lo };
        println!("side {side} lens {lens}: from {inner:.2}, {:.2} seen, {:?}", r.visible, r.moved);
        assert!((0.25..0.65).contains(&inner) && r.visible > 0.9, "{side} {lens}: {inner} {r:?}");
    }
}

/// 200 random scenes: in the picture, seen, and never in something.
#[test]
fn random_scenes() {
    let (mut blocked, mut cut, mut inside, mut poor) = (0, 0, 0, vec![]);
    for seed in 0..200u32 {
        let mut x = seed.wrapping_mul(0x9e37_79b9) | 1;
        let mut r = |a: f32, b: f32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            a + (b - a) * (x as f32 / u32::MAX as f32)
        };
        let (h, w) = (r(0.4, 3.0), r(0.3, 1.5));
        let mut t = format!("mesh body cube size=1\nmesh floor plane size=60\nobj Floor mesh=floor\nobj It mesh=body pos=0,0,{} rot=0,0,{} scale={w},{},{h}\n", h / 2.0, r(-180.0, 180.0), w * 0.7);
        for i in 0..14 {
            let (a, d, z) = (r(0.0, std::f32::consts::TAU), r(1.6, 7.0), r(0.3, 3.5));
            t += &format!("obj B{i} mesh=body pos={},{},{} rot=0,0,{} scale={},{},{z}\n", d * a.cos(), d * a.sin(), z / 2.0, r(0.0, 90.0), r(0.2, 1.3), r(0.2, 1.3));
        }
        let size = kiln_ir::shot::Size::NAMES[(r(1.0, 6.99)) as usize];
        let side = ["front", "left", "back", "right", "front_left"][r(0.0, 4.99) as usize];
        let s = scene(&format!("{t}cam C shot={size} of=It side={side} lens={}", r(24.0, 100.0)));
        let v = one(&s);
        blocked += usize::from(v.visible < 0.8);
        // a close-up of a thing is meant to go over the edges ([`Size::thing`])
        let over = size == "closeup" && v.fill.iter().any(|f| (f - 1.2).abs() < 0.02);
        let out = !over && (v.edges[0] < -1.01 || v.edges[1] > 1.01 || v.edges[3] > 1.01);
        cut += usize::from(out);
        inside += usize::from(v.cost >= 3.0);
        if v.visible < 0.8 || out || v.cost >= 3.0 {
            poor.push((seed, size, v.visible, v.moved));
        }
        // put in place it is the same picture
        let mut p = s.clone();
        shots::place(&mut p, std::slice::from_ref(&v), &[]);
        let c = p.objects.iter().find(|o| matches!(o.kind, ObjKind::Camera(_))).unwrap();
        assert!((0..3).all(|k| (f64::from(c.xf.pos[k]) - v.pos[k]).abs() < 1e-3) && !p.has_shots());
    }
    println!("blocked {blocked}, cut {cut}, too tight {inside} of 200: {poor:?}");
    assert!(blocked <= 4 && cut == 0 && inside <= 2);
}

fn camera(s: &Scene) -> kiln_ir::Camera {
    let all = shots::solve(s, &mut Assets::new(".")).unwrap();
    let mut s = s.clone();
    shots::place(&mut s, &all, &[]);
    let c = s.objects.iter().find(|o| o.name == "C").unwrap();
    let ObjKind::Camera(c) = &c.kind else { panic!() };
    c.clone()
}

/// Blur of a point `z` metres away as a part of the picture's width.
fn blur(c: &kiln_ir::Camera, z: f64) -> f64 {
    let Some(d) = &c.dof else { return 0.0 };
    f64::from(c.lens) * 1e-3 / f64::from(d.fstop) * (1.0 / f64::from(d.focus) - 1.0 / z).abs() / (f64::from(c.sensor) / f64::from(c.lens))
}

#[test]
fn one_word_sets_the_whole_camera() {
    use kiln_ir::shot::Recipe;
    for r in Recipe::ALL {
        let s = scene(&format!("{MAN}obj Cup mesh=body pos=3,1,0.05 scale=0.08,0.08,0.1\ncam C shot={} of=Man", r.name()));
        // the word is what stays in the scene
        let text = kiln_lang::print(&s);
        assert!(text.contains(&format!("shot={} of=Man", r.name())) && !text.contains("lens=") && !text.contains("fstop="), "{text}");
        assert_eq!(kiln_lang::parse(&text).unwrap(), s);
        let (c, v) = (camera(&s), one(&s));
        assert_eq!(c.lens, s.objects.iter().find_map(|o| if let ObjKind::Camera(c) = &o.kind { c.shot.as_ref().map(|s| s.lens()) } else { None }).unwrap());
        assert_eq!(c.dof.is_some(), matches!(r, Recipe::Portrait | Recipe::Macro | Recipe::Product), "{r:?}");
        match r {
            Recipe::Landscape => assert!(v.fill.iter().all(|f| *f < 0.32) && c.lens < 30.0, "{v:?}"),
            Recipe::Top => assert!(v.pos[2] > 2.0 && v.pos[0].hypot(v.pos[1]) < 0.4, "{v:?}"),
            // out of its head, along its front
            Recipe::Pov => assert!((1.5..1.8).contains(&v.pos[2]) && v.pos[1] < -0.15 && v.pos[1] > -0.4, "{v:?}"),
            Recipe::Macro => assert!(v.fill.iter().any(|f| *f > 0.9), "{v:?}"),
            Recipe::Product => assert!((v.edges[0] + v.edges[1]).abs() < 0.02 && v.fill.iter().any(|f| (f - 0.62).abs() < 0.02), "{v:?}"),
            Recipe::Portrait => assert!(v.fill[1] > 0.8 && c.lens == 85.0, "{v:?}"),
        }
    }
}

#[test]
fn a_landscape_needs_no_subject() {
    let s = scene(&format!("{MAN}obj Far mesh=body pos=6,8,1 scale=2,2,2\ncam C shot=landscape"));
    let v = one(&s);
    // everything but the ground is in the picture, nothing is blurred
    assert!(v.edges.iter().all(|e| e.abs() < 1.0) && v.fill[0] > 0.8 && v.visible > 0.9 && camera(&s).dof.is_none(), "{v:?}");
    assert!(kiln_lang::parse("kiln 1\nscene t\ncam C shot=product").is_err());
}

#[test]
fn own_keys_win() {
    let c = camera(&scene(&format!("{MAN}cam C shot=portrait of=Man lens=50 fstop=4 focus=3")));
    let d = c.dof.unwrap();
    assert_eq!((c.lens, d.fstop, d.focus), (50.0, 4.0, 3.0));
    let c = camera(&scene(&format!("{MAN}cam C shot=portrait of=Man fstop=4")));
    let d = c.dof.unwrap();
    assert!(d.fstop == 4.0 && d.focus > 1.0 && d.focus < 3.0, "{d:?}");
    assert!(camera(&scene(&format!("{MAN}cam C shot=portrait of=Man blur=none"))).dof.is_none());
}

#[test]
fn blur_keeps_the_subject_sharp() {
    let far = "obj Back mesh=body pos=0,30,5 scale=60,1,20\n";
    for lens in [35, 50, 85, 135] {
        let at = |b: &str| {
            let s = scene(&format!("{MAN}{far}cam C pos=0,-4,1 rot=90,0,0 lens={lens} blur={b} sharp=Man"));
            let c = camera(&s);
            // from front to back
            for z in [3.85, 4.15] {
                assert!(blur(&c, z) < 0.0021, "{lens} mm {b}: {} at {z}, {:?}", blur(&c, z), c.dof);
            }
            (blur(&c, 34.0), c.dof.unwrap().fstop)
        };
        let ((soft, a), (strong, b)) = (at("soft"), at("strong"));
        assert!(strong >= soft && b <= a && b >= 1.2 && soft <= 0.0121, "{lens} mm: {soft} f/{a}, {strong} f/{b}");
        // as asked, unless the lens cannot open further
        assert!(soft > 0.0108 || a <= 1.3, "{lens} mm: {soft} f/{a}");
    }
    // a distance instead of an object
    let c = camera(&scene(&format!("{MAN}{far}cam C pos=0,-4,1 rot=90,0,0 lens=85 sharp=2.5")));
    assert!((c.dof.unwrap().focus - 2.5).abs() < 1e-6);
}

#[test]
fn it_focuses_on_the_nearest_eye_and_stays_there() {
    let eyes = "mesh ball sphere r=0.02\nobj EyeL mesh=ball parent=Man pos=0.2,-0.5,0.4\nobj EyeR mesh=ball parent=Man pos=-0.2,-0.5,0.4\n";
    let s = scene(&format!("{MAN}{eyes}cam C shot=portrait of=Man side=left\nclip go\ntrack go Man.pos linear 0:0,0,0.9 10:-1,0,0.9\n"));
    let v = one(&s);
    // its left eye is nearer from its left
    assert!((f64::from(camera(&s).dof.unwrap().focus) - (v.pos[0] - 0.1)).abs() < 0.03, "{v:?}");
    let all = kiln_io::phys::lowered(&s, &mut Assets::new(".")).unwrap();
    let t = all.clips.iter().flat_map(|c| &c.tracks).find(|t| t.prop == kiln_ir::Prop::Focus).expect("focus keys");
    assert_eq!(t.values.len(), 11);
    assert!((t.values[10] - t.values[0] - 1.0).abs() < 0.03, "{:?}", t.values);
}

#[test]
fn the_report_says_what_is_sharp() {
    let s = scene(&format!("{MAN}obj Post mesh=body pos=1.2,6,1 scale=0.3,0.3,2\ncam C shot=portrait of=Man\ncam D pos=0,-9,1 rot=90,0,0 lens=85 fstop=1.4 focus=2\n"));
    let r = kiln_io::views::report(&s, None, &mut Assets::new(".")).unwrap();
    assert!(r[0].starts_with("C: portrait Man") && r[0].contains("85mm f/") && r[0].contains("Man yes") && r[0].contains("% of the width"), "{r:?}");
    assert!(r[1].contains("Man no") && r[1].ends_with("fix: cam D sharp=Man"), "{r:?}");
}
