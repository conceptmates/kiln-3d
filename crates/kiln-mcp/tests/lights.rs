//! `add lights=interior` (`kiln_mcp::lightrig`): placement numbers, updates in place, errors.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::Path;

fn server(name: &str) -> (std::path::PathBuf, Server) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("lights-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    (d, s)
}

fn line(d: &Path, start: &str) -> String {
    let t = std::fs::read_to_string(d.join("r.kiln")).unwrap();
    t.lines()
        .find(|l| l.starts_with(start))
        .unwrap_or_else(|| panic!("no {start}: {t}"))
        .to_string()
}

#[test]
fn window_sun_fill_and_lamps_in_one_line() {
    let (d, mut s) = server("main");
    // window in the wall at y=+3, camera at y=-4: the light goes towards -y; same edit as the parts
    let (t, e) = s.call("edit", &json!({"kiln": "add part=window_frame w=2 h=1.5 at=0,3,0.9 name=Win\nadd part=floor_lamp at=2,2,0 name=Lamp\nadd lights=interior"}));
    assert!(!e, "{t}");
    assert!(
        t.contains("lights: Sun through Win, Win_fill, window_frame_glass lets the light in, Lamp_light")
            && t.contains("the start lamp Key is gone") && !t.contains("also lit by"),
        "{t}"
    );
    let fill = line(&d, "light Win_fill area");
    // 35 W/m2 x 2 x 1.5 m, just inside the pane, facing -y
    assert!(
        fill.contains("power=105")
            && fill.contains("size=2,1.5")
            && fill.contains("shape=rectangle"),
        "{fill}"
    );
    let pos = fill
        .split("pos=")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();
    let y: f32 = pos.split(',').nth(1).unwrap().parse().unwrap();
    assert!((2.8..3.0).contains(&y), "{fill}");
    assert!(
        fill.contains("rot=90,0,180")
            || fill.contains("rot=90,0,-180")
            || fill.contains("rot=-90,0,0"),
        "{fill}"
    );
    let sun = line(&d, "light Sun sun");
    let y: f32 = sun
        .split("pos=")
        .nth(1)
        .unwrap()
        .split(',')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    assert!(y > 6.0, "outside: {sun}");
    let g = line(&d, "mat window_frame_glass");
    assert!(
        g.contains("transmission=1") && g.contains("shadow=clear"),
        "{g}"
    );
    assert!(line(&d, "light Lamp_light point").contains("power=40"));
    // again: the same lights change, none are added
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "add lights=interior window=Win fill=40 sun=3"}),
    );
    assert!(!e, "{t}");
    let txt = std::fs::read_to_string(d.join("r.kiln")).unwrap();
    assert_eq!(
        txt.lines().filter(|l| l.starts_with("light ")).count(),
        3,
        "{txt}"
    );
    // the sun through the window took the place of the start lamp
    assert!(!txt.contains("light Key "), "{txt}");
    assert!(
        line(&d, "light Win_fill area").contains("power=120")
            && line(&d, "light Sun").contains("strength=3")
    );
}

#[test]
fn errors_and_parse_help() {
    let (_, mut s) = server("err");
    for (l, want) in [
        ("add lights=interior", "which window?"),
        ("add lights=interior window=Nope", "no object 'Nope'"),
        ("add lights=disco window=Cam", "no light set-up 'disco'"),
        (
            "add lights=interior window=Cam foo=1",
            "'foo' in add lights=",
        ),
    ] {
        let (t, e) = s.call("edit", &json!({"kiln": l}));
        assert!(e && t.contains(want), "{l}: {t}");
    }
    let (t, e) = s.call("edit", &json!({"kiln": "light A area shape=rect size=2,1"}));
    assert!(!e, "{t}");
    // an opacity goes to the colour's fourth number
    let (t, e) = s.call("edit", &json!({"kiln": "mat G base=1,1,1 alpha=0.06"}));
    assert!(!e && t.contains("read alpha=0.06 as base=1,1,1,0.06 alpha=blend"), "{t}");
    let (t, _) = s.call("scene", &json!({}));
    assert!(t.contains("mat G base=1,1,1,0.06 alpha=blend"), "{t}");
    // what the renderer draws is offered
    let (t, _) = s.call("inspect", &json!({"what": "help"}));
    assert!(t.contains(" fog "), "{t}");
}
