//! The line about a camera and the check over time.
use kiln_io::{glb::Assets, views};

fn scene(body: &str) -> kiln_ir::Scene {
    kiln_lang::parse(&format!("kiln 1\nscene t\ntimeline fps=24 frames=0..48\nrender res=1280x720\nmesh body cube size=1\nmesh floor plane size=40\nobj Floor mesh=floor\nobj Man mesh=body pos=0,0,0.9 scale=0.5,0.3,1.8\n{body}")).unwrap()
}
fn line(body: &str) -> String {
    views::report(&scene(body), None, &mut Assets::new(".")).unwrap().join("\n")
}
fn check(body: &str) -> String {
    views::check(&scene(body), None, &mut Assets::new(".")).unwrap().join("\n")
}

/// The number after `key=` of a fix, applied to a camera, solves what it is for.
fn fixed(body: &str, l: &str) -> String {
    let fix = l.split("fix: ").nth(1).unwrap().trim();
    let fix = fix.split(": ").last().unwrap();
    let keys: Vec<&str> = fix.split(' ').skip(2).collect();
    let cam = body.lines().find(|l| l.starts_with("cam ")).unwrap();
    let kept = cam.split(' ').filter(|w| !keys.iter().any(|k| w.split('=').next() == k.split('=').next()));
    let new = kept.chain(keys.iter().copied()).collect::<Vec<_>>().join(" ");
    line(&body.replace(cam, &new))
}

#[test]
fn good_and_bad_cameras() {
    let l = line("cam C pos=0,-6,1 rot=90,0,0");
    assert!(l.starts_with("C: Man ") && l.contains("100% seen") && !l.contains("fix"), "{l}");
    let l = line("cam C shot=closeup of=Man side=front");
    assert!(l.contains("closeup Man") && l.contains("pos=") && !l.contains("fix"), "{l}");

    let near = "cam C pos=0,-2,1 rot=90,0,0 lens=50";
    let l = line(near);
    assert!(l.contains("cut top bottom") && l.contains("fix: cam C lens="), "{l}");
    assert!(!fixed(near, &l).contains("cut"), "{}", fixed(near, &l));

    let wall = "obj Wall mesh=body pos=0,-2,1.5 scale=3,0.1,3\ncam C pos=0,-6,1 rot=90,0,0 fstop=4 focus_obj=Man";
    let l = line(wall);
    assert!(l.contains("Wall hides it") && l.contains("fix: cam C pos="), "{l}");
    assert!(!fixed(wall, &l).contains("hides"), "{}", fixed(wall, &l));

    let away = "cam C pos=0,-6,1 rot=90,0,180 fstop=8 focus_obj=Man";
    let l = line(away);
    assert!(l.contains("not in the picture") && !fixed(away, &l).contains("not in"), "{l} / {}", fixed(away, &l));

    let soft = "cam C pos=0,-6,1 rot=90,0,0 lens=50 fstop=1.4 focus=2";
    let l = line(soft);
    assert!(l.contains("Man no") && fixed(soft, &l).contains("Man yes"), "{l}");
}

#[test]
fn over_time() {
    assert_eq!(check("cam C pos=0,-8,1 rot=90,0,0\nmove C orbit of=Man by=60"), "");
    let l = check("cam C pos=0,-8,1 rot=90,0,0 fstop=8 focus_obj=Man\nmove C pan by=120 frames=0..48 ease=linear");
    assert!(l.contains("Man is not in the picture") && l.contains("..48"), "{l}");
    let l = check("obj Wall mesh=body pos=0,-3,1.5 scale=6,0.1,3\ncam C pos=0,-8,1 rot=90,0,0 fstop=8 focus_obj=Man\nmove C dolly by=6");
    assert!(l.contains("Wall hides Man") && l.contains("goes through Wall"), "{l}");
    let l = check("cam C pos=0,-8,1 rot=90,0,0\nclip c\ntrack c C.pos linear 0:0,-8,1 20:0.2,-8,1 21:3,-8,1 48:3.2,-8,1");
    assert!(l.contains("C f21: it jumps (2.8"), "{l}");
}

#[test]
fn what_it_is_about() {
    // the wall behind is larger and nearer to the middle, and is not the subject
    let l = line("obj Wall mesh=body pos=0,3,1.2 scale=6,0.2,2.4\ncam C pos=0,-6,1.2 rot=90,0,0");
    assert!(l.starts_with("C: Man "), "{l}");
    // a part stands for the whole
    let l = line("mesh ball sphere r=0.3\nobj Head mesh=ball parent=Man pos=0,0,0.6\ncam C pos=0,-8,1.9 rot=90,0,0");
    assert!(l.starts_with("C: Man "), "{l}");
    // nearer than the whole on purpose
    let l = line("mesh ball sphere r=0.3\nobj Ball mesh=ball pos=2,0,1\ncam C shot=closeup of=Ball");
    assert!(l.contains("closeup Ball") && l.contains("100% seen") && !l.contains("cut"), "{l}");
    // hidden from everywhere: no place to offer
    let l = line("obj Box mesh=body pos=0,0,1.5 scale=3\ncam C shot=full of=Man");
    assert!(l.contains("fix: move Box"), "{l}");
}

#[test]
fn only_while_it_is_used() {
    let cams = "cam A pos=0,-8,1 rot=90,0,0 fstop=8 focus_obj=Man\ncam B pos=0,-8,1 rot=90,0,180 fstop=8 focus_obj=Man\n";
    assert!(check(cams).contains("B f0..48: Man is not in the picture"));
    let l = check(&format!("{cams}shot one frames=0..40 cam=A\nshot two frames=41..48 cam=B"));
    assert_eq!(l, "B f41..48: Man is not in the picture");
}

/// `clip=` cuts away what is nearer than it, a wall too: that hides nothing, and the camera does not stand in it.
#[test]
fn a_wall_cut_away_hides_nothing() {
    let shows = |clip: &str| line(&format!("obj Wall mesh=body pos=0,-3,0 scale=8,0.2,4\ncam C pos=0,-6,0.9 rot=90,0,0{clip}\n"));
    assert!(shows("").contains("Wall hides it"), "{}", shows(""));
    let cut = shows(" clip=3.5,100");
    assert!(cut.contains("100% seen") && !cut.contains("Wall"), "{cut}");
}

/// A hand 6 cm before the camera: Kiln's renderers show it, Blender's own near value and a written `clip=` do not, and that is said.
#[test]
fn what_a_near_limit_takes_away_is_said() {
    let scene = |mode: &str, clip: &str| {
        let t = format!("kiln 1\nscene s\nrender mode={mode}\ntimeline fps=24 frames=0..48\nmesh m cube size=0.02\nobj Hand mesh=m\nobj Tree mesh=m pos=0,3,0 scale=60\ncam C rot=90,0,0 focus_obj=Tree fstop=8{clip}\nclip go\ntrack go Hand.pos linear 0:0,1,0 24:0,0.06,0 48:0,1,0\n");
        kiln_lang::parse(&t).unwrap()
    };
    let cuts = |mode: &str, clip: &str| views::cuts(&scene(mode, clip), &mut Assets::new(".")).unwrap().into_iter().map(|l| l.1).collect::<String>();
    for mode in ["fast", "pt"] {
        assert_eq!(cuts(mode, ""), "");
    }
    let l = cuts("blender", "");
    assert!(l.starts_with("C: Blender draws nothing nearer than 0.1 m: Hand is missing from ") && l.ends_with("at f25; to show it: cam C clip=0.01,1000"), "{l}");
    assert_eq!(cuts("blender", " clip=0.01,1000"), "");
    assert!(cuts("pt", " clip=0.2,1000").starts_with("C: clip= cuts away what is nearer than 0.2 m: Hand "));
    // every reply about the camera has it, but not for a value somebody chose
    let says = |s: &kiln_ir::Scene| views::report(s, None, &mut Assets::new(".")).unwrap().join("\n");
    assert!(says(&scene("blender", "")).contains("! C: Blender draws nothing nearer"));
    assert!(!says(&scene("blender", " clip=0.2,1000")).contains("nearer") && !says(&scene("pt", "")).contains("nearer"));
}

/// Which side it sees: the front of a thing is its own -Y, not the world's.
#[test]
fn it_says_which_side_it_sees() {
    let turned = |pos: &str| line(&format!("obj Ann mesh=body pos=9,9,0.9 scale=0.5,0.3,1.8 rot=0,0,90\ncam C pos={pos} focus_obj=Ann fstop=8\n"));
    for (pos, side) in [("15,9,1", "front;"), ("9,15,1", "its left;"), ("3,9,1", "behind;"), ("9,3,1", "its right;"), ("13,5,1", "its front right;"), ("9,8.9,9", "above;")] {
        let l = turned(&format!("{pos} rot={}", aim(pos)));
        assert!(l.contains(&format!("from {side}")) || l.contains(&format!("from its {side}")), "{pos}: {l}");
    }
}
fn aim(pos: &str) -> String {
    let p: Vec<f64> = pos.split(',').map(|v| v.parse().unwrap()).collect();
    let d = [9.0 - p[0], 9.0 - p[1], 0.9 - p[2]];
    format!("{},0,{}", 90.0 + d[2].atan2(d[0].hypot(d[1])).to_degrees(), (-d[0]).atan2(d[1]).to_degrees())
}

/// A wall or a floor that ends in the picture with plain world behind it is said; a horizon, a sky, a wall that fills it are not.
#[test]
fn where_the_set_ends() {
    let room = |wall: f64, floor: f64, more: &str| {
        let s = format!(
            "kiln 1\nscene t\ntimeline fps=24 frames=0..48\nrender res=1280x720\n{more}mesh body cube size=1\nmesh floor plane size={floor}\nobj Floor mesh=floor\n\
             obj Man mesh=body pos=0,0,0.9 scale=0.5,0.3,1.8\nobj Wall mesh=body pos=0,2,2 scale={wall},0.1,4\ncam C pos=0,-6,1.2 rot=90,0,0 lens=35 focus_obj=Man fstop=8\n"
        );
        kiln_lang::parse(&s).unwrap()
    };
    let says = |s: &kiln_ir::Scene| views::report(s, None, &mut Assets::new(".")).unwrap().join("\n");
    let l = says(&room(4.0, 400.0, ""));
    assert!(l.contains("the set ends in the picture: Wall (") && l.contains("(left)") && l.contains("(right)") && !l.contains("Floor"), "{l}");
    let l = says(&room(4.0, 20.0, ""));
    assert!(l.contains("Floor (far end)"), "{l}");
    for whole in [room(30.0, 20.0, ""), room(4.0, 400.0, "world hdri=\"sky.hdr\"\n")] {
        assert!(!says(&whole).contains("the set ends"), "{}", says(&whole));
    }
    let c = views::check(&room(4.0, 400.0, ""), None, &mut Assets::new(".")).unwrap().join("\n");
    assert!(c.contains("C f0..48: the set ends in the picture (Wall)"), "{c}");
}

/// Every camera line sees the scene as it is drawn: code, physics, geo graphs, bones, at the frame it films.
#[test]
fn as_it_is_drawn() {
    // code moves the man away
    let code = "code Go frame { Man.pos.x = 10 + frame*0.1 }";
    let l = line(&format!("{code}\ncam C shot=full of=Man side=front"));
    assert!(l.contains("100% seen") && l.contains("pos=10"), "{l}");
    let l = line(&format!("{code}\ncam C pos=0,-6,1 rot=90,0,0 fstop=8 focus_obj=Man"));
    assert!(l.contains("Man is not in the picture"), "{l}");
    // a ball that falls out of the picture
    let l = check("mesh ball sphere r=0.5\nobj Ball mesh=ball pos=0,0,8\nbody Ball active\nbody Floor passive\ncam C pos=0,-6,8 rot=90,0,0 fstop=8 focus_obj=Ball");
    assert!(l.contains("Ball is not in the picture"), "{l}");
    // a row made by a graph
    let l = line("obj Post mesh=body pos=0,9,0.5\nobj Row mesh=body pos=0,0,0.5\ngeo Row array inst=Post count=6\ncam C shot=full of=Row side=front");
    assert!(l.starts_with("C: Row 18% high 60% wide") && !l.contains("hides"), "{l}");
    // hidden things hide nothing, nor does what the camera does not see
    let wall = |w: &str| line(&format!("mat Cull cull=true\nmesh card plane size=6 mat=Cull\n{w}\ncam C shot=full of=Man side=front"));
    for w in [
        "obj Wall mesh=body pos=0,-1,1.5 scale=6,0.1,3 camera=off",
        "obj Wall mesh=body pos=0,-1,1.5 scale=6,0.1,3\nclip c\ntrack c Wall.vis step 0:0 30:1",
        "obj Wall mesh=card pos=0,-1,1.5 rot=-90,0,0",
    ] {
        let l = wall(w);
        assert!(l.contains("100% seen") && !l.contains("around"), "{w}: {l}");
    }
    let l = wall("obj Wall mesh=card pos=0,-1,1.5 rot=90,0,0");
    assert!(l.contains("around"), "its front hides: {l}");
}

/// Bones: the solver, the line and the check use the bent mesh.
#[test]
fn a_rig_that_walks_away() {
    let s = "mesh skin cube size=1\nobj Rig pos=0,0,0\nbone Rig.root head=0,0,0 tail=0,0,1\npose Rig.root frame=0 loc=0,0,0\npose Rig.root frame=30 loc=6,0,0\nobj Hat mesh=skin parent=Rig bone=root\ncam C shot=full of=Hat side=front when=30";
    let l = line(s);
    let x: f64 = l.split("pos=").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    assert!(l.starts_with("C at f30: ") && l.contains("100% seen") && x > 4.0, "{l}");
}

/// A camera is composed and judged in its own cut, and for a thing that grows in at its full size.
#[test]
fn in_its_own_cut() {
    let walk = "clip c\ntrack c Man.pos linear 0:-12,0,0.9 48:12,0,0.9\ncam A pos=0,-9,1 rot=90,0,0\n";
    let cuts = "\nshot one frames=0..23 cam=A\nshot two frames=24..48 cam=B";
    let l = line(&format!("{walk}cam B shot=full of=Man side=front{cuts}"));
    assert!(l.starts_with("B at f24: Man ") && l.contains("pos=0,") && l.contains("100% seen"), "{l}");
    let l = check(&format!("{walk}cam B shot=full of=Man side=front{cuts}"));
    assert!(l.contains("B f") && l.contains("Man is not in the picture"), "{l}");
    let grow = "obj Title mesh=body pos=0,0,3\nclip c\ntrack c Title.scale linear 0:0,0,0 12:2,0.1,0.5\ncam C shot=full of=Title side=front";
    let l = line(grow);
    assert!(l.starts_with("C at f12: Title 60% high") || l.starts_with("C at f12: Title ") && l.contains("100% seen"), "{l}");
    assert!(!check(grow).contains("Title"), "{}", check(grow));
    // larger than the picture on every side
    let l = check("cam C pos=0,-0.4,0.9 rot=90,0,0 fstop=8 focus_obj=Man");
    assert!(l.contains("Man is larger than the picture"), "{l}");
}

/// A shot of something without a mesh says so, and a film that uses it is no film.
#[test]
fn nothing_to_film() {
    let none = "obj Null pos=3,3,1\ncam N shot=portrait of=Null";
    assert_eq!(line(none), "! N: Null has no mesh to film; shot= needs of= a visible thing");
    let e = kiln_io::phys::lowered(&scene(none), &mut Assets::new(".")).unwrap_err();
    assert!(e.to_string().starts_with("cam N: Null has no mesh"), "{e}");
    let l = line("obj Late mesh=body hide=true\ncam N shot=full of=Late");
    assert!(l.contains("Late is hidden at f0"), "{l}");
    // hidden at first: composed where it is there
    let l = line("obj Late mesh=body pos=0,0,3 hide=true\nclip c\ntrack c Late.vis step 0:0 12:1\ncam N shot=full of=Late");
    assert!(l.starts_with("N at f12: Late ") && l.contains("100% seen"), "{l}");
}

/// Beyond the far plane nothing is drawn.
#[test]
fn as_far_as_the_camera_sees() {
    let l = line("obj Moon mesh=body pos=0,0,2000 scale=1200\ncam C shot=full of=Moon");
    assert!(l.contains("100% seen") && !l.contains("beyond"), "{l}");
    let far = "obj Moon mesh=body pos=0,0,2000 scale=1200\ncam C pos=0,-3000,2000 rot=90,0,0 fstop=8 focus_obj=Moon";
    let l = line(far);
    assert!(l.contains("0% seen") && l.contains("beyond clip=0.1,1000") && l.contains("fix: cam C clip=0.01,10000"), "{l}");
    // what is above and below the picture is cut, not hidden
    let l = fixed(far, &l);
    assert!(l.contains("100% seen") && l.contains("cut top bottom") && !l.contains("hides"), "{l}");
}

/// Thousands of things: a camera is still answered at once, and what it says is the same.
#[test]
fn thousands_of_things() {
    let mut s = String::from("obj Hill mesh=body pos=0,30,1 scale=2,2,3\n");
    for i in 0..5000 {
        let (x, y) = (i % 100, i / 100);
        s += &format!("obj Stone{i} mesh=body pos={},{},0.1 scale=0.1\n", x as f32 - 49.5, y as f32 + 3.0);
    }
    for cam in ["pos=0,-6,1 rot=90,0,0 focus_obj=Man fstop=8", "shot=full of=Man side=front", "shot=landscape"] {
        let sc = scene(&format!("{s}cam A {cam}"));
        let t = std::time::Instant::now();
        let l = kiln_io::views::report(&sc, None, &mut Assets::new(".")).unwrap();
        eprintln!("{cam}: {:.3} s: {}", t.elapsed().as_secs_f64(), l[0].chars().take(200).collect::<String>());
        assert!(t.elapsed().as_secs() < 30, "{cam}: {:?}", t.elapsed());
        assert!(cam.contains("landscape") || l[0].contains("Man yes"), "{l:?}");
    }
}

/// A `fix:` can be pasted as it stands: names in quotes, numbers in the axes of what carries the camera.
#[test]
fn fixes_can_be_pasted() {
    let rig = "obj Rig pos=5,0,0 rot=0,0,90\nobj Screen mesh=body pos=0,-3,1.5 scale=8,0.1,2\n";
    let l = line(&format!("{rig}cam \"Cam 1\" parent=Rig pos=-6,5,0.9 rot=90,0,-90 focus_obj=Man"));
    let fix = l.split("fix: ").nth(1).unwrap_or_else(|| panic!("{l}")).to_string();
    assert!(fix.starts_with("cam \"Cam 1\" pos="), "{l}");
    let l = line(&format!("{rig}{} parent=Rig focus_obj=Man", fix));
    assert!(l.contains("100% seen") || l.contains("9% seen"), "{fix}\n{l}");
}

/// Every place `kiln cam` offers over a shoulder can be asked for with side= and angle=.
#[test]
fn places_over_a_shoulder_can_be_asked_for() {
    let two = "obj Dog mesh=body pos=0.4,-2.4,0.9\n";
    let cam = |k: &str| scene(&format!("{two}cam O shot=over_shoulder of=Man over=Dog {k}"));
    let places = |s: &kiln_ir::Scene, n| kiln_io::shots::places_of(s, s.objects.iter().find(|o| o.name == "O").unwrap().id, n, &mut Assets::new(".")).unwrap();
    let all = places(&cam(""), 4);
    assert!(all.len() > 1);
    for p in &all {
        let got = places(&cam(&format!("side={} angle={}", p.asks[0], p.asks[1])), 1).remove(0);
        let off = (0..3).map(|k| (got.pos[k] - p.pos[k]).powi(2)).sum::<f64>().sqrt();
        assert!(off < 0.1 || got.moved != [0.0; 2], "{:?}: {off}", p.asks);
    }
}
