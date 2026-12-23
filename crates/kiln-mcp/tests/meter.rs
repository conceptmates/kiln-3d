//! The light meter and lamps by their roles (`kiln_mcp::{meter, roles}`): numbers against closed forms, reports, `add lights=main,soft,edge`.
use kiln_ir::math::{Mat4, IDENTITY};
use kiln_ir::{AreaShape, Light, LightKind};
use kiln_mcp::meter::level;
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};

struct S(PathBuf, Server);

impl S {
    fn new(tag: &str, scene: &str) -> S {
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("meter-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("r.kiln"), scene).unwrap();
        let mut s = Server::new(Config::stub(d.clone(), 0));
        let (t, e) = s.call("scene", &json!({"open": "r.kiln"}));
        assert!(!e, "{t}");
        S(d, s)
    }
    fn edit(&mut self, k: &str) -> String {
        let (t, e) = self.1.call("edit", &json!({"kiln": k}));
        assert!(!e, "{k}: {t}");
        t
    }
    fn err(&mut self, k: &str) -> String {
        let (t, e) = self.1.call("edit", &json!({"kiln": k}));
        assert!(e, "{k}: {t}");
        t
    }
    fn light(&mut self, sel: &str) -> String {
        let a = if sel.is_empty() { json!({"what": "light"}) } else { json!({"what": "light", "sel": sel}) };
        let (t, e) = self.1.call("inspect", &a);
        assert!(!e, "{t}");
        t
    }
    fn line(&self, start: &str) -> String {
        let t = std::fs::read_to_string(self.0.join("r.kiln")).unwrap();
        t.lines().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start}: {t}")).to_string()
    }
}

/// `z` metres above the middle, looking down.
fn above(z: f64) -> Mat4 {
    let mut m = IDENTITY;
    m[2][3] = z;
    m
}
fn near(a: f64, b: f64, part: f64) {
    assert!((a - b).abs() <= part * b.abs(), "{a}, not {b}");
}

#[test]
fn the_meter_agrees_with_what_can_be_calculated() {
    let area = |shape: AreaShape, size: f32| {
        let mut l = Light::new(LightKind::Area);
        (l.power, l.shape, l.size) = (10.0, shape, [size; 2]);
        l
    };
    // far away an area lamp is a point of P / (pi d^2)
    near(level(&area(AreaShape::Square, 0.02), &above(2.0), [0.0; 3]), 10.0 / (PI * 4.0), 1e-3);
    // a disk of the radius r right above: P / (pi (d^2 + r^2))
    near(level(&area(AreaShape::Disk, 2.0), &above(1.0), [0.0; 3]), 10.0 / (2.0 * PI), 5e-3);
    // a big soft lamp gives as much in all, a grid of 10 degrees on a wide lamp puts it straight down: 1 W on 1 m2
    let mut l = area(AreaShape::Square, 1.0);
    l.power = 1.0;
    l.spread = 10f32.to_radians();
    near(level(&l, &above(0.5), [0.0; 3]), 1.0, 0.03);
    assert_eq!(level(&l, &above(0.5), [0.7, 0.0, 0.0]), 0.0);
    // behind the lamp it is dark
    assert_eq!(level(&l, &above(-0.5), [0.0; 3]), 0.0);
    // soft edges keep the power: far away nothing changes
    for shape in [AreaShape::Square, AreaShape::Disk] {
        let (even, mut soft) = (area(shape, 0.5), area(shape, 0.5));
        soft.soft = 0.8;
        near(level(&soft, &above(5.0), [0.0; 3]), level(&even, &above(5.0), [0.0; 3]), 0.01);
    }
    // a spot in its middle is a point; half way over its soft edge half of it
    let mut l = Light::new(LightKind::Spot);
    (l.power, l.cone, l.blend) = (100.0, 60f32.to_radians(), 1.0);
    near(level(&l, &above(2.0), [0.0; 3]), 100.0 / (16.0 * PI), 1e-6);
    let c: f64 = 0.5 * (1.0 + 30f64.to_radians().cos());
    let x = 2.0 * (1.0 - c * c).sqrt() / c;
    near(level(&l, &above(2.0), [x, 0.0, 0.0]), 50.0 / (4.0 * PI * (4.0 + x * x)), 1e-3);
    // a sun is its strength, and a warm lamp less than a white one
    let mut l = Light::new(LightKind::Sun);
    l.power = 4.0 * kiln_ir::LUX_PER_W_M2;
    near(level(&l, &above(0.0), [0.0; 3]), 4.0, 1e-6);
    l.temp = Some(2700.0);
    assert!((1.6..2.4).contains(&level(&l, &above(0.0), [0.0; 3])));
}

const HERO: &str = "kiln 1
scene r
mesh box cube size=1
mesh floor plane size=40
obj Floor mesh=floor
obj Hero mesh=box pos=0,0,0.5
cam Cam pos=0,-6,1.5 lens=50 rot=80,0,0
";

#[test]
fn a_report_says_what_reaches_the_thing() {
    let mut s = S::new(
        "report",
        &format!(
            "{HERO}obj Wall mesh=box scale=3,0.1,3 pos=0,2.5,1.5\n\
             light Key area power=60 size=0.5 pos=1.5,-2,2.5 rot=45,0,37\n\
             light Behind area power=300 size=0.5 pos=0,4,1 rot=90,0,180\n\
             light Weak area power=2 size=0.5 pos=-1.5,-2,2.5 rot=45,0,-37\n\
             light Off point power=100 pos=-1,-3,2 hide=true\n\
             light Lantern point power=1 pos=-3,1,1\n"
        ),
    );
    let t = s.light("");
    let of = |n: &str| t.lines().find(|l| l.starts_with(n)).unwrap_or_else(|| panic!("{n}: {t}")).to_string();
    assert!(of("Key ").contains("at Hero: 1.8 ") && of("Key ").contains("W/m2, main lamp; side 37 up 39"), "{t}");
    assert!(of("Behind ").contains("at Hero: nothing, Wall hides it; side 180"), "{t}");
    assert!(of("Off ").contains("at Hero: nothing, it is hidden"), "{t}");
    assert!(of("Weak ").contains("at Hero: -4.9 stops; side -37"), "{t}");
    // the same measured at something else
    let t = s.light("Wall");
    assert!(t.contains("at Wall: ") && t.contains("Behind"), "{t}");
    let one = s.light("Key");
    assert!(one.contains("Key") && !one.contains("Weak"), "{one}");
    // the review speaks of what points at the thing, not of lamps for the background
    let (t, _) = s.1.call("render", &json!({}));
    assert!(t.contains("! light Behind never reaches Hero: Wall hides it"), "{t}");
    assert!(!t.contains("light Lantern reaches"), "{t}");
    assert!(t.contains("! light Weak reaches Hero at -4.9 stops against Key") && t.contains("light Weak power=15"), "{t}");
}

#[test]
fn a_lamp_for_one_thing_gives_the_others_nothing() {
    let mut s = S::new("only", &format!("{HERO}obj Side mesh=box pos=2,0,0.5\nlight Key area power=60 size=0.5 pos=1.5,-2,2.5 rot=45,0,37 only=Hero\n"));
    let t = s.light("");
    assert!(t.contains("on Hero ") && !t.contains("on Floor") && t.contains("left out by only= "), "{t}");
    assert!(t.contains("W/m2, main lamp"), "{t}");
    assert!(s.light("Side").contains("at Side: nothing, its only= names other things"), "{}", s.light("Side"));
}

#[test]
fn a_keyed_lamp_is_measured_at_the_frame() {
    let mut s = S::new("keys", &format!("{HERO}timeline fps=24 frames=1..24\nlight Key area power=60 size=0.5 pos=1.5,-2,2.5 rot=45,0,37\nlight B point power=100 pos=-1.5,-2,2.5\nclip a\ntrack a B.power linear 1:0 24:100\n"));
    assert!(s.light("B").contains("at Hero: nothing, no power"), "{}", s.light("B"));
    let (t, _) = s.1.call("inspect", &json!({"what": "light", "sel": "B", "frame": 24}));
    assert!(t.contains("at Hero: -") && !t.contains("nothing"), "{t}");
}

#[test]
fn three_lamps_in_one_line() {
    let mut s = S::new("roles", HERO);
    let t = s.edit("add lights=main,soft,edge of=Hero");
    assert!(t.contains("lights on Hero: Key 3 W/m2, Fill -3 stops (1/8 of main), Rim +0.5 stops; twice the power = +1 stop"), "{t}");
    // 6 R from the middle of a cube of 1 m, 50 degrees to the right of the camera and 40 up
    let (d, up, az) = (6.0 * 0.75f64.sqrt(), 40f64.to_radians(), (-40f64).to_radians());
    let want = [d * up.cos() * az.cos(), d * up.cos() * az.sin(), 0.5 + d * up.sin()];
    let key = s.line("light Key area");
    let pos: Vec<f64> = key.split(' ').find_map(|w| w.strip_prefix("pos=")).unwrap().split(',').map(|x| x.parse().unwrap()).collect();
    assert!(pos.iter().zip(want).all(|(a, b)| (a - b).abs() < 2e-3), "{key}: {want:?}");
    assert!(!key.contains("temp") && !key.contains("color"), "{key}");
    assert!(s.line("light Rim spot").contains("cone=75 blend=1") && s.line("light Rim").contains(" only=Hero"), "{}", s.line("light Rim"));
    assert!(!key.contains("only="), "{key}");
    let t = s.light("");
    for x in ["at Hero: 3 W/m2, main lamp; side 50 up 40, looks 15° wide", "at Hero: -3 stops; side -55 up 20, looks 40° wide", "at Hero: +0.5 stops; side -145 up 25, looks 15° wide"] {
        assert!(t.contains(x), "{x}: {t}");
    }
    // again: the same lamps, their colours stay and are measured in
    s.edit("light Key temp=2700");
    let warm = s.line("light Key");
    s.edit("add lights=main,soft,edge of=Hero");
    assert!(s.line("light Key").contains("temp=2700") && s.line("light Key") != warm);
    assert!(s.light("Key").contains("at Hero: 3 W/m2, main lamp"), "{}", s.light("Key"));
    let n = std::fs::read_to_string(s.0.join("r.kiln")).unwrap().lines().filter(|l| l.starts_with("light ")).count();
    assert_eq!(n, 3);
    // one lamp, from the other side and stronger; an area lamp that becomes a spot
    let t = s.edit("add lights=edge of=Hero side=120 stops=1 name=Fill");
    assert!(t.contains("Fill +1 stop; also lit by Key 0 stops, Rim +0.5 stops"), "{t}");
    assert!(s.line("light Fill spot").contains("blend=1") && !s.line("light Fill").contains(" size="));
    assert!(s.light("Fill").contains("side 120 up 25"));
}

#[test]
fn the_camera_turns_them_all_and_a_pattern_stays() {
    let mut s = S::new("side", &HERO.replace("pos=0,-6,1.5 lens=50 rot=80,0,0", "pos=6,0,1.5 lens=50 rot=80,0,90"));
    s.edit("add lights=main of=Hero");
    let (d, up, az) = (6.0 * 0.75f64.sqrt(), 40f64.to_radians(), 50f64.to_radians());
    let x = d * up.cos() * az.cos();
    assert!(s.line("light Key").contains(&format!("pos={},", (x * 1000.0).round() / 1000.0)), "{} {x}", s.line("light Key"));
    s.edit("light Key pattern=window aim=Hero");
    let small = s.line("light Key").split(' ').find(|w| w.starts_with("size=")).unwrap().to_string();
    s.edit("add lights=main of=Hero side=-30");
    assert!(s.line("light Key").contains(&small), "{small}: {}", s.line("light Key"));
    assert!(s.line("obj Key_pattern").contains("parent=Key"));
    assert!(s.light("Key").contains("side -30 up 40"), "{}", s.light("Key"));
}

#[test]
fn several_things_groups_and_walls() {
    let mut s = S::new(
        "more",
        &format!("{HERO}obj Set pos=5,0,0\nobj A mesh=box parent=Set pos=0,0,0.5\nobj B mesh=box parent=Set pos=2,0,0.5\nobj Wall mesh=box scale=8,0.1,6 pos=0,1.7,3\n"),
    );
    // the group is 3 x 1 x 1: its middle at x=6
    s.edit("add lights=main of=Set name=SetKey");
    let a = s.line("light SetKey");
    s.edit("add lights=main of=A,B name=SetKey");
    assert_eq!(s.line("light SetKey"), a);
    // the edge lamp lights the things of its last line, without only= the floor too
    s.edit("add lights=edge of=A,B name=SetRim");
    assert!(s.line("light SetRim").contains(" only=A,B"));
    s.edit("add lights=edge of=Set name=SetRim");
    assert!(s.line("light SetRim").contains(" only=Set"));
    s.edit("light SetRim only=none");
    s.edit("add lights=edge of=A name=SetRim");
    assert!(!s.line("light SetRim").contains("only="));
    // the wall 1.15 m behind takes the edge lamp closer, not through it
    s.edit("add lights=edge of=Hero");
    assert!(s.light("Rim").contains("+0.5 stops") || s.light("Rim").contains("main lamp"), "{}", s.light("Rim"));
    assert!(!s.light("Rim").contains("Wall hides it"), "{}", s.light("Rim"));
    // a thing that code makes, by its name
    s.edit("code Two { obj(Pawn, mesh=box, pos=[-6,0,0.5]) }");
    let t = s.edit("add lights=main of=Pawn name=PawnKey");
    assert!(t.contains("lights on Pawn: PawnKey 3 W/m2"), "{t}");
    s.edit("add lights=edge of=Pawn name=PawnRim");
    assert!(s.line("light PawnRim").contains(" only=Pawn"));
    assert!(s.light("PawnRim").contains("-> Pawn "), "{}", s.light("PawnRim"));
    // the whole block by its name
    s.edit("add lights=edge of=Two name=PawnRim");
    assert!(s.line("light PawnRim").contains(" only=Two"));
    let e = s.err("light PawnRim only=Pawm");
    assert!(e.contains("unknown obj 'Pawm'"), "{e}");
    s.edit("obj Wall pos=0,0.75,3");
    let e = s.err("add lights=edge of=Hero");
    assert!(e.contains("no room for edge: Wall is ") && e.contains(" m from Hero; side="), "{e}");
}

#[test]
fn errors_name_the_way_out() {
    let mut s = S::new("errors", &format!("{HERO}light Day sun strength=2 rot=30,0,0\nlight Late area power=5 hide=true\nobj Rig\nlight Hung point power=5 parent=Rig\n"));
    for (k, want) in [
        ("add lights=main", "lights on what? of=<thing>"),
        ("add lights=main of=Hera", "no object 'Hera'"),
        ("add lights=main,disco of=Hero", "no role 'disco': main, soft or edge"),
        ("add lights=main of=Hero side=left", "degrees from the camera: -40 is the picture's left"),
        ("add lights=main,soft,edge of=Hero side=-40", "side= is for one lamp: add lights=main of=Hero side=-40, then add lights=soft,edge of=Hero"),
        ("add lights=main of=Hero size=0.4", "degrees, 5 hard to 90 soft; metres afterwards: light Key size=0.4"),
        ("add lights=main of=Hero name=Floor", "Floor is an object: name=Floor2"),
        ("add lights=main of=Hero name=Day", "Day is a sun: name=Day2"),
        ("add lights=main of=Hero name=Late", "Late is hidden: light Late hide=false"),
        ("add lights=main of=Hero name=Hung", "Hung hangs on Rig: name=Hung2"),
        ("add lights=main of=Hero power=5", "'power' in add lights=main"),
    ] {
        let e = s.err(k);
        assert!(e.contains(want), "{k}: {e}");
    }
    // a sun that is there is the main lamp: the others fit it
    let t = s.edit("add lights=soft,edge of=Hero");
    assert!(t.contains("Fill -3 stops (1/8 of main), Rim +0.5 stops; also lit by Day 0 stops"), "{t}");
    assert!(s.light("Day").contains("2 W/m2, main lamp"), "{}", s.light("Day"));
}

/// Twelve lamps, each measured by the path tracer on a white patch that faces it.
#[cfg(feature = "render")]
#[test]
fn the_meter_reads_what_pt_draws() {
    use kiln_render::{Assets, RenderRequest, Session};
    let mut gpu = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let mut bad = vec![];
    for lamp in [
        "area power=4 size=0.05 pos=0,0,1",
        "area power=6 size=1.1547 pos=0,0,1",
        "area power=3 size=0.5 spread=90 pos=0,0,1",
        "area power=1 size=0.5 spread=60 pos=0,0,1",
        "area power=5 shape=disk size=0.8 soft=0.6 pos=0,0,1",
        "area power=5 shape=rectangle size=0.8,0.3 spread=90 pos=0,0,1 rot=25,0,0",
        "area power=4 size=0.3 scale=2,2,2 pos=0,0,1",
        "point power=15 radius=0.05 pos=0,0,1",
        "point power=25 radius=0.05 temp=2700 pos=0,0,1",
        "spot power=15 radius=0.02 cone=75 blend=1 pos=0,0,1",
        "spot power=20 radius=0.02 cone=75 blend=1 pos=0,0,1 rot=20,0,0",
        "sun strength=1.4 angle=1 rot=0,0,0",
    ] {
        let s = kiln_lang::parse(&format!(
            "kiln 1\nscene s\nrender res=32x32 view=Standard\nworld color=0,0,0\nmat W base=0.8,0.8,0.8 rough=1 spec=0\nmesh p plane size=0.02\n\
             obj Patch mesh=p mat=W\ncam C pos=0,0,0.3 rot=0,0,0 ortho=0.01\nlight L {lamp}\n"
        ))
        .unwrap();
        let o = s.objects.iter().find(|o| o.name == "L").unwrap();
        let kiln_ir::ObjKind::Light(l) = &o.kind else { panic!() };
        let want = level(l, &o.xf.matrix(), [0.0; 3]);
        let id = gpu.load(&s, &mut Assets::new(".")).unwrap();
        gpu.reset_history();
        let f = gpu.render(&RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(32, 32, 256) }).unwrap();
        gpu.unload(id).unwrap();
        let mut sum = [0f64; 3];
        for p in f.rgba.chunks(4) {
            for (s, v) in sum.iter_mut().zip(p) {
                let v = f64::from(*v) / 255.0;
                *s += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
        let y = sum.map(|x| x / 1024.0);
        assert!(y.iter().all(|v| *v < 0.97), "{lamp}: too bright to measure, {y:?}, meter {want:.3}");
        let got = (0.2126 * y[0] + 0.7152 * y[1] + 0.0722 * y[2]) * PI / 0.8;
        if (got / want - 1.0).abs() > 0.05 {
            bad.push(format!("{lamp}: pt {got:.3}, meter {want:.3}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
