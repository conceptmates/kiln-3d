//! What a scene means is no fault (second check of p2/real1: every test names its finding).
use kiln_check::{apply, check, Finding, Report};
use kiln_ir::{ObjKind, Scene};

const MATS: &str = "mat ground base=0.35,0.3,0.25 rough=0.8 x={\"jolteon_shader\":\"rough=0.7+0.2*noise(pos*2);base=base*(0.8+0.4*noise(pos))\"}
mat paint base=0.5,0.1,0.08 rough=0.4 bevel=0.01 x={\"jolteon_shader\":\"rough=0.3+0.2*noise(pos*5)\"}
mesh floor plane size=12
mesh box cube size=1
mesh ball sphere r=0.4 seg=128 rings=64
obj Floor mesh=floor mat=ground
";
const SUN: &str = "light Key sun strength=3 temp=5000 angle=2 rot=50,0,-50\n";
const SKY: &str = "world color=0.04,0.05,0.07\n";
const CAM: &str = "cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0\n";

fn film(name: &str, world: &str, own: &str) -> Scene {
    let t = format!("kiln 1\nscene {name}\ntimeline fps=24 frames=1..96\nrender mode=pt\n{world}{MATS}{CAM}{own}");
    kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"))
}

fn yard(own: &str) -> Scene {
    film("yard", SKY, &format!("{SUN}{own}"))
}

fn find<'a>(r: &'a Report, rule: &str) -> Option<&'a Finding> {
    r.findings.iter().find(|f| f.rule == rule)
}

fn has(s: &Scene, rule: &str) -> bool {
    find(&check(s, "."), rule).is_some()
}

/// Applies the fix of `rule`.
fn fixed(s: &Scene, rule: &str) -> Scene {
    let r = check(s, ".");
    let f = find(&r, rule).unwrap_or_else(|| panic!("no {rule}: {}", r.text()));
    apply(s, &f.fix).unwrap_or_else(|e| panic!("{e}: {:?}", f.fix))
}

fn obj<'a>(s: &'a Scene, name: &str) -> &'a kiln_ir::Object {
    s.objects.iter().find(|o| o.name == name).unwrap()
}

/// Turn about z, in degrees from -180 to 180.
fn turn(s: &Scene, name: &str) -> f32 {
    let a = obj(s, name).xf.rot[2].to_degrees();
    a - 360.0 * (a / 360.0).round()
}

/// new-1, new-5: one dark beat, or the night after a day, is no scene that is too dark.
#[test]
fn a_lamp_counts_at_its_strongest_moment() {
    for keys in [
        "track Fl Bulb.power linear 1:300 44:300 46:0.02 50:0.02 52:300 96:300",
        "track Fl Bulb.power linear 1:300 30:300 40:0 60:0 70:300 96:300",
    ] {
        let s = film("hall", "world color=0,0,0\n", &format!("light Bulb point power=300 pos=1,-2,3\nobj Box mesh=box mat=paint pos=0,0,0.5\nclip Fl\n{keys}\n"));
        let r = check(&s, ".");
        for rule in ["light-level", "flat-light", "no-key"] {
            assert!(find(&r, rule).is_none(), "{keys}: {}", r.text());
        }
    }
    // a flickering candle does not make a flat picture good
    let own = "light Candle point power=0.2 pos=1,-2,1\nobj Box mesh=box mat=paint pos=0,0,0.5\n";
    let flicker = "clip Fl\ntrack Fl Candle.power linear 1:0.2 10:0.14 20:0.2 30:0.12 96:0.2\n";
    for own in [own.to_string(), format!("{own}{flicker}")] {
        assert!(
            has(
                &film("hall", "world color=0.8,0.8,0.8\n", &own),
                "flat-light"
            ),
            "{own}"
        );
    }
}

/// old-10: a lamp with keys gets its keys changed, and then it is done.
#[test]
fn a_fix_of_a_keyed_lamp_works() {
    for keys in ["1:0.2 96:0.2", "1:0 24:0.2 96:0.2"] {
        let s = film("hall", "world color=0,0,0\n", &format!("light Spot spot power=300 cone=60 pos=2,-3,3 rot=48,0,35\nobj Box mesh=box mat=paint pos=0,0,0.5\nclip In\ntrack In Spot.power linear {keys}\n"));
        let t = fixed(&s, "light-level");
        assert!(!has(&t, "light-level"), "{keys}: {}", kiln_lang::print(&t));
    }
}

/// old-1: a spot lights its circle well, whatever faint lamp stands beside it.
#[test]
fn a_faint_lamp_does_not_make_a_spot_dark() {
    let spot = "light Spot spot power=900 cone=20 pos=0,-0.5,4 rot=7,0,0\nobj Box mesh=ball mat=paint pos=0,0,0.4\n";
    for more in [
        "",
        "light Candle point power=2 temp=2000 radius=0.02 pos=1.5,0.5,0.6\n",
        "light Fill point power=0.01 pos=0,-2,3\n",
    ] {
        let s = film("stage", "world color=0,0,0\n", &format!("{spot}{more}"));
        assert!(!has(&s, "light-level"), "{more}: {}", check(&s, ".").text());
    }
}

/// new-9: a small LED does not hide that the room is dark.
#[test]
fn a_small_led_is_no_light_source() {
    let led = "mat green base=0,0,0 emit=0.1,1,0.2 emit_strength=2\nmesh led sphere r=0.01\nobj Led mesh=led mat=green pos=0.6,-1,1\n";
    let s = film("room", "world color=0,0,0\n", &format!("light Key area power=1 size=1 pos=2,-3,3 rot=45,0,35\nobj Box mesh=box mat=paint pos=0,0,0.5\n{led}"));
    assert!(has(&s, "light-level"), "{}", check(&s, ".").text());
}

/// new-12: white and black backdrops, and the neutral light of a studio.
#[test]
fn a_studio_stays_neutral() {
    let boxes = "light SoftL area power=300 size=2 pos=-3,-3,3 rot=48,0,-45\nlight SoftR area power=120 size=2 pos=3,-3,3 rot=48,0,45\n";
    let s = film("perfume", "world color=0.2,0.2,0.2\n", &format!("mat WhiteSweep base=1,1,1 rough=0.6\nmesh sweep plane size=10\nobj Sweep mesh=sweep mat=WhiteSweep pos=0,0,0.01\nobj Bottle mesh=box mat=paint pos=0,0,0.5\n{boxes}"));
    let r = check(&s, ".");
    assert!(
        find(&r, "pure-colour").is_none() && find(&r, "one-colour").is_none(),
        "{}",
        r.text()
    );
    let s = film("ring", "world color=0,0,0\n", &format!("mat Void base=0,0,0 rough=0.9\nobj Backdrop mesh=box mat=Void pos=0,3,2 scale=9,0.1,6\nobj Ring mesh=ball mat=paint pos=0,0,0.5\n{boxes}"));
    assert!(!has(&s, "pure-colour"), "{}", check(&s, ".").text());
}

/// new-13: the lamp in the hand of who films stays there.
#[test]
fn a_flashlight_stays_in_the_hand() {
    let at = |name: &str| {
        film("walk", "world color=0,0,0\n", &format!("light {name} spot power=900 cone=50 pos=0.6,-5.9,1.9 rot=76,0,0\nobj Box mesh=box mat=paint pos=0,0,0.5\n"))
    };
    assert!(!has(&at("Flashlight"), "key-axis"));
    assert!(
        has(&at("Main"), "key-axis"),
        "{}",
        check(&at("Main"), ".").text()
    );
}

/// new-14: an overcast moor and a beach at dusk.
#[test]
fn soft_light_stays_soft() {
    let box_ = "obj Box mesh=box mat=paint pos=0,0,0.5\n";
    let sky = "world color=0.55,0.6,0.65 strength=1";
    for (name, world, sun) in [
        ("moor", format!("{sky} fog=0.02\n"), "strength=0.1 angle=30"),
        ("moor", format!("{sky}\n"), "strength=0.1 angle=30"),
        ("dusk_beach", format!("{sky}\n"), "strength=0.05 angle=1"),
    ] {
        let s = film(
            name,
            &world,
            &format!("{box_}light Sun sun {sun} rot=60,0,40\n"),
        );
        let r = check(&s, ".");
        assert!(
            find(&r, "flat-light").is_none() && find(&r, "weak-sun").is_none(),
            "{name}: {}",
            r.text()
        );
    }
    let s = film(
        "field",
        &format!("{sky}\n"),
        &format!("{box_}light Sun sun strength=0.05 angle=1 rot=60,0,40\n"),
    );
    assert!(has(&s, "flat-light"));
}

/// A real sky (`sky=true`) with its sun has the light and the colours of its hour; without one its sun is missing, but not
/// under closed clouds.
#[test]
fn a_real_sky_has_the_light_of_its_hour() {
    let of = |clouds: &str, own: &str| {
        let own = format!("obj Box mesh=box mat=paint pos=0,0,0.5\n{own}");
        film("yard", &format!("world sky=true{clouds}\n"), &own)
    };
    // noon, late, dusk; and a sun lamp of the scene's own
    for sun in [
        "rot=20,0,40 sky=true",
        "rot=84,0,40 sky=true",
        "rot=95,0,40 sky=true",
        "rot=50,0,40 strength=3",
    ] {
        let r = check(&of("", &format!("light Sun sun {sun}\n")), ".");
        for rule in [
            "flat-light",
            "one-colour",
            "weak-sun",
            "light-level",
            "no-key",
        ] {
            assert!(find(&r, rule).is_none(), "{sun}: {}", r.text());
        }
    }
    let bare = of("", "");
    let t = fixed(&bare, "flat-light");
    let ObjKind::Light(l) = &obj(&t, "Sun").kind else {
        panic!("no lamp")
    };
    assert!(l.sky && l.temp.is_none() && !has(&t, "flat-light"));
    assert!(!has(&of(" clouds=overcast", ""), "flat-light"));
    // the line of its sun has a factor: a hundredth is too dark, and the fix goes back to about 1, not to its 3 W/m2
    let dark = of(
        " strength=0.01",
        "light Sun sun strength=0.01 rot=20,0,40 sky=true\n",
    );
    let lit = fixed(&dark, "light-level");
    let ObjKind::Light(l) = &obj(&lit, "Sun").kind else {
        panic!("no lamp")
    };
    let factor = l.power / kiln_ir::LUX_PER_W_M2;
    assert!((0.7..1.4).contains(&factor), "{factor}");
    // an evening sun behind the camera goes to the side and stays as low as it is
    let low = fixed(&of("", "light Sun sun rot=80,0,0 sky=true\n"), "key-axis");
    let tilt = obj(&low, "Sun").xf.rot[0].to_degrees();
    assert!(
        (tilt - 80.0).abs() < 0.6 && !has(&low, "key-axis"),
        "{tilt}"
    );
}

/// A photo and a 360 picture light what stands in them: no main light is missing. A sun lamp beside them is judged.
#[test]
fn a_picture_lights_what_stands_in_it() {
    let dir = std::env::temp_dir().join(format!("kiln-check-place-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bark = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../kiln-io/tests/fixtures/pine_bark.jpg"
    );
    std::fs::copy(bark, dir.join("photo.jpg")).unwrap();
    // grey all round, the sun at azimuth 90 degrees, 45 degrees high
    let (w, h) = (64usize, 32usize);
    let mut f = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {h} +X {w}\n").into_bytes();
    for i in 0..w * h {
        f.extend([128, 128, 128, if i == 8 * w + 16 { 142 } else { 128 }]);
    }
    std::fs::write(dir.join("round.hdr"), f).unwrap();
    let of = |world: &str, sun: &str| {
        let own = format!("obj Box mesh=box mat=paint pos=0,0,0.5\n{sun}");
        check(&film("yard", &format!("world {world}\n"), &own), &dir)
    };
    let sun = |rot: &str| format!("light Sun sun strength=3 {rot}\n");
    for world in ["photo=photo.jpg lens=28", "pano=round.hdr ground=1.6"] {
        for own in ["", &sun("angle=1 rot=40,0,180")] {
            let r = of(world, own);
            for rule in [
                "flat-light",
                "one-colour",
                "weak-sun",
                "light-level",
                "sun-vs-sky",
            ] {
                assert!(find(&r, rule).is_none(), "{world} {own}: {}", r.text());
            }
        }
        let r = of(world, &sun("angle=0 rot=40,0,180"));
        assert!(find(&r, "hard-shadow").is_some(), "{world}: {}", r.text());
    }
    // the sun in the picture and the lamp throw two shadows
    let r = of("pano=round.hdr ground=1.6", &sun("angle=1 rot=50,0,-50"));
    assert!(r.text().contains("in the picture"), "{}", r.text());
    // nobody can read it: no word on the light
    let r = of("photo=gone.jpg", "");
    assert!(find(&r, "flat-light").is_none(), "{}", r.text());
    std::fs::remove_dir_all(&dir).ok();
}

/// Sceptic: colours in keys are colours.
#[test]
fn coloured_keys_are_no_neutral_light() {
    let lamps = "light Red area power=300 size=1 pos=2,-3,3 rot=45,0,35\nlight Blue area power=300 size=1 pos=-2,-3,3 rot=45,0,-35\nobj Box mesh=box mat=paint pos=0,0,0.5\n";
    let keys = "clip Cc\ntrack Cc Red.color linear 1:1,0.05,0.05 96:1,0.3,0.05\ntrack Cc Blue.color linear 1:0.05,0.1,1 96:0.1,0.4,1\n";
    let w = "world color=0.02,0.02,0.02\n";
    assert!(
        has(&film("club", w, lamps), "one-colour"),
        "{}",
        check(&film("club", w, lamps), ".").text()
    );
    assert!(!has(
        &film("club", w, &format!("{lamps}{keys}")),
        "one-colour"
    ));
}

/// Trees by hand: the trunk stays under its crown; leaves stay on their stem (new-6).
#[test]
fn parts_that_touch_stay_together() {
    let mut avenue = String::from(
        "mesh trunk cylinder r=0.12 depth=2 verts=64\nmesh crown sphere r=0.8 seg=128 rings=64\n",
    );
    for i in 0..8 {
        let (x, y) = ((i % 4) as f32 * 2.0 - 3.0, (i / 4) as f32 * 2.0);
        avenue += &format!("obj Trunk{i} mesh=trunk mat=paint pos={x},{y},1\nobj Crown{i} mesh=crown mat=paint pos={x},{y},2.6\n");
    }
    let mut plant = String::from(
        "mesh stem cylinder r=0.004 depth=0.6 verts=64\nobj Stem mesh=stem mat=paint pos=0,0,0.3\n",
    );
    for i in 0..10 {
        let x = if i % 2 == 0 { 0.06 } else { -0.06 };
        plant += &format!(
            "obj Leaf{i} mesh=box mat=paint pos={x},0,{} scale=0.12,0.03,0.002\n",
            0.1 + 0.05 * i as f32
        );
    }
    let mut wall = String::new();
    for i in 0..64 {
        let (row, k) = (i / 8, i % 8);
        let x = k as f32 * 0.255 - 1.0 + (row % 2) as f32 * 0.127;
        wall += &format!(
            "obj Brick{i} mesh=box mat=paint pos={x},0,{} scale=0.25,0.12,0.075\n",
            row as f32 * 0.08 + 0.0375
        );
    }
    let crates: String = (0..12)
        .map(|i| {
            format!(
                "obj Crate{i} mesh=box mat=paint pos={},0,{} scale=0.6,0.6,0.6\n",
                (i % 4) as f32 * 0.605 - 0.9,
                (i / 4) as f32 * 0.6 + 0.3
            )
        })
        .collect();
    for (what, t) in [
        ("avenue", avenue),
        ("plant", plant),
        ("wall", wall),
        ("crates", crates),
    ] {
        let r = check(&yard(&t), ".");
        for rule in ["clones", "even-spacing"] {
            assert!(find(&r, rule).is_none(), "{what}: {}", r.text());
        }
    }
}

/// old-7b: one touching pair does not hide a field of copies, and stays as it is.
#[test]
fn a_touching_pair_leaves_the_others_to_judge() {
    let mut t = String::from("mesh Rock sphere r=0.15 seg=128 rings=64\n");
    for i in 0..30 {
        let j = (i * i * 7 % 10) as f32 / 10.0;
        let (x, y) = (
            (i % 6) as f32 * 0.9 - 2.4 + 0.3 * j,
            (i / 6) as f32 * 0.9 + 0.25 * j,
        );
        t += &format!("obj Rock{i} mesh=Rock mat=paint pos={x},{y},0.15\n");
    }
    t += "obj Rock30 mesh=Rock mat=paint pos=-2.4,0.2,0.15\n";
    let s = yard(&t);
    let r = check(&s, ".");
    let f = find(&r, "clones").unwrap_or_else(|| panic!("{}", r.text()));
    assert!(
        !f.fix
            .iter()
            .any(|l| l.starts_with("obj Rock0 ") || l.starts_with("obj Rock30 ")),
        "{:?}",
        f.fix
    );
}

/// new-7: an audience looks at the stage.
#[test]
fn a_crowd_keeps_its_direction() {
    let mut t = String::new();
    for i in 0..12 {
        let (x, y) = ((i % 4) as f32 * 0.9 - 1.3, (i / 4) as f32 * 1.1);
        t += &format!("obj Person{i} mesh=box mat=paint pos={x},{y},0.85 scale=0.5,0.3,1.7\n");
    }
    let s = yard(&t);
    assert!(!has(&s, "even-spacing"), "{}", check(&s, ".").text());
    let r = check(&s, ".");
    if find(&r, "clones").is_some() {
        let t = fixed(&s, "clones");
        for i in 0..12 {
            let (n, h) = (
                format!("Person{i}"),
                obj(&t, &format!("Person{i}")).xf.scale[2],
            );
            assert!(
                turn(&t, &n).abs() <= 10.5 && (h / 1.7 - 1.0).abs() < 0.06,
                "{n}: {} {h}",
                turn(&t, &n)
            );
        }
    }
}

/// new-19: trees under a root that lies on its side are not tipped over.
#[test]
fn a_y_up_root_keeps_its_trees_upright() {
    let mut t =
        String::from("mesh Tree cone r1=0.3 r2=0.02 depth=1.4 verts=64\nobj Forest rot=90,0,0\n");
    for i in 0..6 {
        t += &format!(
            "obj Tree{i} mesh=Tree mat=paint parent=Forest pos={},0.7,{} rot=-90,0,0\n",
            i as f32 * 1.1 - 2.5,
            (i * i % 3) as f32 * -0.8
        );
    }
    let r = check(&yard(&t), ".");
    assert!(find(&r, "clones").is_none(), "{}", r.text());
}

/// new-2: swaps of things that have nothing in common go together.
#[test]
fn two_new_things_are_no_conflict() {
    let f = |name: &str| Finding {
        rule: "simple-object",
        names: vec![name.into()],
        why: String::new(),
        fix: vec![
            format!("rm {name}"),
            format!("add asset=polyhaven:x_{name} at=1,2,0 scale=2"),
        ],
        gain: 1.0,
        swap: true,
    };
    let (a, b) = (f("Sofa"), f("Table"));
    let (lines, left) = kiln_check::merge(&[&a, &b]);
    assert!(lines.len() == 4 && left.is_empty(), "{lines:?} {left:?}");
}

/// new-8: wet and polished surfaces stay so under a library texture.
#[test]
fn a_wet_road_stays_wet() {
    let road = |rough: f32| {
        let s = yard(&format!("mat WetWood base=0.3,0.18,0.09 rough={rough}\nobj Deck mesh=box mat=WetWood pos=0,0,0.2 scale=4,3,0.4 rot=0,0,20\n"));
        let r = check(&s, ".");
        find(&r, "bare-material")
            .unwrap_or_else(|| panic!("{}", r.text()))
            .fix
            .join("\n")
    };
    assert!(
        road(0.06).contains("rough=0.06") && road(0.06).contains("mr_tex="),
        "{}",
        road(0.06)
    );
    assert!(!road(0.6).contains("rough="), "{}", road(0.6));
}

/// old-21: one key off the path of a baked track is a glitch, also when the thing rests.
#[test]
fn a_glitch_at_rest_is_named() {
    let baked = |bad: usize| -> String {
        let keys: Vec<String> = (0..48)
            .map(|i| format!("{}:0,0,{}", i * 2 + 1, if i == bad { 1.7 } else { 0.4 }))
            .collect();
        format!(
            "obj Ball mesh=ball mat=paint pos=0,0,0.4\nclip Act\ntrack Act Ball.pos linear {}\n",
            keys.join(" ")
        )
    };
    assert!(has(&yard(&baked(17)), "speed-jump"));
    assert!(!has(&yard(&baked(99)), "speed-jump"));
}

/// old-24 and the sceptic: a chain comes to rest inside the film, and rests on both ends when it did.
#[test]
fn a_chain_comes_to_rest() {
    for keys in [
        "60:0,0,0 80:0,25,0 96:0,0,0",
        "1:0,0,0 60:0,0,0 78:0,25,0 96:0,0,0",
    ] {
        let mut t = String::from("mesh seg cylinder r=0.08 depth=0.4 verts=64\nclip Wag\n");
        for i in 0..4 {
            let at = if i == 0 {
                "pos=0,0,0.4".to_string()
            } else {
                format!("parent=Seg{} pos=0,0,0.4", i - 1)
            };
            t += &format!("obj Seg{i} mesh=seg mat=paint {at}\n");
        }
        for i in 0..4 {
            t += &format!("track Wag Seg{i}.rot linear {keys}\n");
        }
        let t = fixed(&yard(&t), "in-sync");
        for tr in &t.clips[0].tracks {
            let (last, n) = (tr.times[tr.times.len() - 1], tr.values.len());
            let ends = [&tr.values[..3], &tr.values[n - 3..]].concat();
            assert!(
                last <= 96.01 && ends.iter().all(|x| x.abs() < 1e-4),
                "{keys}: {:?} {:?}",
                tr.times,
                tr.values
            );
        }
    }
}

/// old-25: two crates are no tall crate.
#[test]
fn stacked_crates_are_not_one() {
    let s = yard("mat wood base=0.3,0.2,0.1 rough=0.4\nobj CrateLow mesh=box mat=wood pos=0,-1,0.3 scale=0.6,0.6,0.6\nobj CrateTop mesh=box mat=wood pos=0,-1,0.9 scale=0.6,0.6,0.6\n");
    for f in check(&s, ".")
        .findings
        .iter()
        .filter(|f| f.rule == "simple-object")
    {
        let rm = f.fix.iter().find(|l| l.starts_with("rm ")).unwrap();
        assert!(
            !(rm.contains("CrateLow") && rm.contains("CrateTop")),
            "{:?}",
            f.fix
        );
    }
}
