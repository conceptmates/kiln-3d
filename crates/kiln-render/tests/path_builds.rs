//! The builds of the path tracer (kiln patch k160): a scene takes the smallest that has all it needs at any time, and that draws what the
//! whole one draws. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_ir::Prop;
use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 96;
/// Lamp, sun and sky; rough metal, a clear coat, glass, a leaf that lets light through, a see-through card and a glowing ball.
const YARD: &str = "kiln 1\nscene t\ntimeline fps=24 frames=0..23\nrender view=Standard\nWORLD\n\
    mat floor base=0.6,0.5,0.4 rough=0.6\nmat metal base=0.9,0.7,0.4 metal=1 rough=0.35\nmat paint base=0.5,0.05,0.04 rough=0.4 clearcoat=1 clearcoat_rough=0.05\n\
    mat glass base=1,1,1 rough=0 transmission=1 ior=1.45\nmat leaf base=0.2,0.5,0.1 rough=0.7 translucency=0.5\nmat card base=0.2,0.3,0.8,0.4 alpha=blend\n\
    mat glow base=0,0,0 emit=1,0.6,0.3 emit_strength=4\nMORE\n\
    mesh f plane size=8 mat=floor\nmesh a sphere r=0.4 mat=metal\nmesh b sphere r=0.4 mat=paint\nmesh c sphere r=0.4 mat=glass\n\
    mesh d plane size=0.8 mat=leaf\nmesh e plane size=0.8 mat=card\nmesh g sphere r=0.1 mat=glow\n\
    obj F mesh=f\nobj A mesh=a pos=-0.9,0,0.4\nobj B mesh=b pos=0,0,0.4\nobj C mesh=c pos=0.9,0,0.4\nobj D mesh=d pos=-0.5,0.9,0.7 rot=70,0,0\n\
    obj E mesh=e pos=0.4,-0.7,0.4 rot=90,0,0\nobj G mesh=g pos=0.45,-0.4,0.1\n\
    light s sun rot=50,0,30 strength=2 angle=2\nlight l area pos=-1,-1,2 rot=30,0,-30 power=40 size=0.5\n\
    cam Cam pos=0,-4,1.6 rot=72,0,0 fov=40\n";
/// A room, open in front: boards and rust from node graphs (`kernel_pathtrace_pause`), a mirror ball that moves while the shutter is open,
/// frosted glass, a spot and a point lamp, and a lens with depth of field.
const ROOM: &str = "kiln 1\nscene r\ntimeline fps=24 frames=0..23\nrender view=Standard shutter=0.5\nWORLD\n\
    mat boards planks()\nmat old rust()\nmat white base=0.8,0.8,0.78 rough=0.5\nmat red base=0.7,0.1,0.08 rough=0.6\nmat mirror base=0.95,0.95,0.95 metal=1 rough=0.02\n\
    mat ice base=0.9,0.95,1 rough=0.2 transmission=1 ior=1.5\nMORE\n\
    mesh f cube size=1 mat=boards\nmesh w cube size=1 mat=white\nmesh r cube size=1 mat=red\nmesh b sphere r=0.35 mat=mirror\nmesh c cube size=0.5 mat=ice\nmesh o cube size=0.4 mat=old\n\
    obj Floor mesh=f pos=0,0,-0.05 scale=4,4,0.1\nobj Back mesh=w pos=0,2,1.2 scale=4,0.1,2.6\nobj Left mesh=r pos=-2,0,1.2 scale=0.1,4,2.6\n\
    obj Right mesh=w pos=2,0,1.2 scale=0.1,4,2.6\nobj Top mesh=w pos=0,0,2.5 scale=4,4,0.1\n\
    obj Ball mesh=b\nobj Ice mesh=c pos=0.9,-0.2,0.25 rot=0,0,25\nobj Old mesh=o pos=-1.1,0.4,0.2 rot=0,0,-15\n\
    light l point pos=-0.6,-0.5,2 power=60 radius=0.1\nlight s spot pos=1.2,-1,2.2 rot=35,0,40 power=80 radius=0.05\n\
    clip go\ntrack go Ball.pos linear 0:-0.4,0.6,0.35 1:0.6,0.6,0.35\n\
    cam Cam pos=0,-3.6,1.2 rot=84,0,0 lens=30 fstop=0.4 focus=3.8\n";
const SKY: &str = "world color=0.4,0.5,0.7";
const MIST: &str = "world color=0.4,0.5,0.7 fog=0.08 fog_noise=0.6 fog_noise_size=0.7 fog_min=-4,-4,-1 fog_max=4,4,3";
const HAZE: &str = "world color=0.4,0.5,0.7 fog=0.06 fog_min=-4,-5,-1 fog_max=4,4,3";
/// An object more in front, its material first.
const BOX: &str = "mesh m cube size=0.4 mat=extra\nobj M mesh=m pos=-0.3,-0.9,0.25 rot=0,0,30";
const SKIN: &str = "mat extra base=0.8,0.5,0.38 rough=0.5 subsurface=1 subsurface_radius=0.05,0.02,0.01";
const PROGRAM: &str = "mat extra base=0.8,0.5,0.38 rough=0.5 x={\"jolteon_shader\":\"base = base * noise(pos * 9.0);\"}";
const HAIR: &str = "mat hair base=0.3,0.15,0.05 rough=0.4\nstrands M count=3000 length=0.12 width=0.004 mat=hair";
const RAIN: &str = "particles Rain pos=0,-0.5,1.2 from=box area=2,1,0.8 rate=300 warm=0.5 life=1 vel=0,0,-1 draw=dot size=0.05 color=#5cf";

fn session(text: &str, world: &str, more: &str) -> Option<Session> {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            return None;
        }
    };
    let text = text.replace("WORLD", world).replace("MORE", more);
    s.load(&kiln_lang::parse(&text).unwrap_or_else(|e| panic!("{e:?}\n{more}")), &mut Assets::new(".")).unwrap();
    Some(s)
}

/// Frame 12 with the build `want` and with the whole one.
fn compare(want: &str, text: &str, world: &str, more: &str) {
    let Some(mut s) = session(text, world, more) else { return };
    let mut look = |whole: bool| {
        s.whole_path_tracer(whole);
        let f = s.render_frame(12, &RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) }).unwrap();
        (f.rgba, s.path_tracer())
    };
    let ((small, took), (whole, all)) = (look(false), look(true));
    assert_eq!((took, all), (want, "whole"), "{more}");
    // the same steps in another program: a driver may round a few sums another way, and then a path goes elsewhere
    let share = |by: u8| small.iter().zip(&whole).filter(|(a, b)| a.abs_diff(**b) > by).count() as f64 / small.len() as f64;
    let mean = |v: &[u8]| v.iter().map(|b| f64::from(*b)).sum::<f64>() / v.len() as f64;
    let (far, a, b) = (share(8), mean(&small), mean(&whole));
    eprintln!("{want}: {:.4} of the values are not the same, {far:.4} over 8 of 255 off, means {a:.3} and {b:.3}", share(0));
    if let Ok(dir) = std::env::var("KILN_TEST_OUT") {
        let row = 4 * N as usize;
        let both: Vec<u8> = small.chunks(row).zip(whole.chunks(row)).flat_map(|(a, b)| [a, b].concat()).collect();
        let place = if text == YARD { "yard" } else { "room" };
        std::fs::write(format!("{dir}/{want}_{place}.png"), kiln_render::encode_png(2 * N, N, &both).unwrap()).unwrap();
    }
    assert!(a > 40.0 && share(0) < 0.005 && far < 0.001 && (a - b).abs() < 0.02, "{more}");
}

/// The build that the first frame takes, and the last one after it.
fn builds(world: &str, more: &str) -> Option<[&'static str; 2]> {
    let mut s = session(YARD, world, more)?;
    Some([0, 23].map(|f| {
        s.render_frame(f, &RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(16, 16, 1) }).unwrap();
        s.path_tracer()
    }))
}

#[test]
fn lean_looks_like_whole() {
    compare("lean", YARD, SKY, "");
    compare("lean", ROOM, SKY, "");
}

#[test]
fn fur_looks_like_whole() {
    compare("fur", YARD, SKY, &format!("{SKIN}\n{BOX}\n{HAIR}"));
    compare("fur", ROOM, SKY, &format!("{SKIN}\n{BOX}\n{HAIR}"));
}

#[test]
fn film_looks_like_whole() {
    compare("film", YARD, MIST, &format!("{PROGRAM}\n{BOX}\n{HAIR}"));
    compare("film", ROOM, HAZE, &format!("{SKIN}\n{BOX}\n{HAIR}"));
}

#[test]
fn sparks_looks_like_whole() {
    compare("sparks", YARD, SKY, RAIN);
    compare("sparks", ROOM, HAZE, &format!("{PROGRAM}\n{BOX}\n{RAIN}"));
}

#[test]
fn plain_looks_like_whole() {
    let catcher = "mesh h sphere r=0.2 mat=white2\nmat white2 base=0.8,0.8,0.8 rough=0.5\nobj H mesh=h pos=0.9,-0.8,0.3 holdout=true";
    compare("plain", YARD, SKY, &format!("mat extra base=0.8,0.5,0.38 rough=0.5 bevel=0.05\n{BOX}\n{catcher}"));
    compare("plain", ROOM, HAZE, &format!("ramp bands constant 0:0.28,0.28,0.34 0.35:0.62,0.62,0.68 0.7:1,1,1\nmat extra base=0.8,0.5,0.38 toon=bands\n{BOX}\n{catcher}"));
}

#[test]
fn clouds_of_fog_take_the_whole_one() {
    compare("whole", YARD, SKY, "mat puff volume=2 volume_soft=0.5\nmesh p sphere r=0.5\nobj Puff mesh=p pos=0.7,-0.6,0.7 mat=puff");
}

/// Water has a build of its own, from the first frame on.
#[test]
fn water_takes_the_sea() {
    let Some(took) = builds(SKY, "water Sea wind=5 detail=0.1") else { return };
    assert_eq!(took, ["sea"; 2]);
}

/// What comes later in a film is in the path tracer from its first frame, so no picture waits for a second one, and all come from one.
#[test]
fn what_comes_later_counts_from_the_first_frame() {
    let late = "clip go\ntrack go M.vis step 0:0 0.5:1";
    for (want, more) in [
        ("sparks", RAIN.replace("warm=0.5", "frames=12..23")),
        ("fur", format!("{SKIN}\n{BOX}\n{HAIR}\n{late}")),
        ("whole", format!("mat extra volume=2 volume_soft=0.5\n{BOX}\n{late}")),
        ("plain", format!("mat extra base=0.8,0.5,0.38 rough=0.5 bevel=0.05\n{BOX}\n{late}")),
    ] {
        let Some(took) = builds(SKY, &more) else { return };
        assert_eq!(took, [want; 2], "{more}");
    }
}

/// `kiln_parts` (jolteon-gpu) looks at the scene without its keys. A new kind of key stops this file from compiling: say here why it cannot
/// bring a part into the picture later, or let `kiln_parts` look at its keys.
#[test]
fn no_key_brings_a_part_in() {
    use Prop::*;
    for p in Prop::ALL {
        match p {
            Pos | Rot | Quat | Scale | Morph => {} // places and shapes: every part is the same wherever its object is
            Focus | Fstop | Lens | Shift => {}     // cameras: in every build
            Power | Color | Radius | Angle | Cone | Size => {} // lamps: in every build
            Vis => {}                              // hidden objects count: see the test above
        }
    }
}
