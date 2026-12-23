//! A scene beside a real picture: `inspect what=look sel=<file>` and `comp <name> grade like=<file>`, against the stub renderer,
//! whose picture is a grey ramp whatever the scene is.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

fn server(name: &str) -> (PathBuf, Server) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("likeness-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    (d, s)
}

/// The stub's picture with other colours, as a photo.
fn photo(to: &Path, k: [f32; 3]) {
    let i = kiln_mcp::backend::ramp(480, 270);
    let px = i.rgba.as_chunks::<4>().0.iter().map(|c| {
        let of = |n: usize| (f32::from(c[n]) * k[n]).round().min(255.0) as u8;
        [of(0), of(1), of(2), 255]
    });
    let p = kiln_io::photo::Photo { w: 480, h: 270, px: px.collect(), cut: false, plain: true };
    std::fs::write(to, kiln_io::photo::png(&p).unwrap()).unwrap();
}

#[test]
fn a_real_picture_becomes_an_ordinary_grade() {
    let (d, mut s) = server("grade");
    photo(&d.join("warm.png"), [1.0, 0.86, 0.66]);
    photo(&d.join("same.png"), [1.0; 3]);
    let comp = || std::fs::read_to_string(d.join("r.kiln")).unwrap().lines().filter(|l| l.starts_with("comp ")).map(String::from).collect::<Vec<_>>();
    let (t, e) = s.call("edit", &json!({"kiln": "comp Grain grain amount=0.1\ncomp Match grade like=warm.png\nworld color=0.1,0.1,0.1"}));
    assert!(!e && t.contains("grade like warm.png: dark/middle/light were"), "{t}");
    let c = comp();
    assert!(c.len() >= 2 && c[0].starts_with("comp Grain") && c[1].starts_with("comp Match color_balance") && c[1].contains("gain_color="), "{c:?}");
    assert!(!c.iter().any(|l| l.contains("like=")), "only numbers stay: {c:?}");
    // a second one takes the place of the first
    let (t, e) = s.call("edit", &json!({"kiln": "comp Match grade like=same.png"}));
    assert!(!e && t.contains("is met already"), "{t}");
    assert_eq!(comp().len(), 1, "{:?}", comp());
    let (t, e) = s.call("edit", &json!({"kiln": "comp Match grade like=same.png"}));
    assert!(!e && t.starts_with("unchanged @rev") && t.contains("same.png is met already"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "comp Match grade like=none.png"}));
    assert!(e && t.contains("E_LIKE") && t.contains("none.png"), "{t}");
}

#[test]
fn a_grade_waits_in_a_held_list_like_any_line() {
    let (d, mut s) = server("held");
    photo(&d.join("warm.png"), [1.0, 0.86, 0.66]);
    let file = || std::fs::read_to_string(d.join("r.kiln")).unwrap();
    // the mistake is in another line: nothing goes in, and the grade is not wrong
    let (t, e) = s.call("edit", &json!({"kiln": "world color=0.1,0.1,x\ncomp Match grade like=warm.png\nmesh c cube"}));
    assert!(e && t.contains("2 of 3 lines are good, held") && t.contains("at 1:") && !t.contains("at 2:"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "fix 1: world color=0.1,0.1,0.1"}));
    assert!(!e && t.contains("grade like warm.png") && file().contains("comp Match color_balance") && file().contains("mesh c"), "{t}");
    // the mistake is the picture: its own line has it, and `fix` takes the right one
    let (t, e) = s.call("edit", &json!({"kiln": "mesh d cube\ncomp Match grade like=none.png"}));
    assert!(e && t.contains("1 of 2 lines are good, held") && t.contains("E_LIKE at 2:") && !file().contains("mesh d"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "fix 2: comp Match grade like=warm.png"}));
    assert!(!e && t.contains("grade like warm.png") && file().contains("mesh d") && !file().contains("like="), "{t}");
}

#[test]
fn a_picture_is_measured_and_compared() {
    let (d, mut s) = server("look");
    photo(&d.join("warm.png"), [1.0, 0.86, 0.66]);
    photo(&d.join("mine.png"), [0.6; 3]);
    let (t, e) = s.call("inspect", &json!({"what": "look", "sel": "warm.png"}));
    assert!(!e && t.contains("brightness (0 black") && t.contains("colours: #") && t.contains("light yellow"), "{t}");
    let (t, e) = s.call("inspect", &json!({"what": "look", "sel": "warm.png vs=mine.png"}));
    assert!(!e && t.contains("render exposure=") && t.contains("comp Match color_balance"), "{t}");
    assert!(kiln_check::tokens(&t) < 420, "{} tokens: {t}", kiln_check::tokens(&t));
    // words are still words
    let (t, e) = s.call("inspect", &json!({"what": "looks", "sel": "rainy city neon"}));
    assert!(!e && t.contains("neon-night"), "{t}");
}
