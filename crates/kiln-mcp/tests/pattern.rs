//! `light .. pattern=` (`kiln_mcp::pattern`): the numbers for each kind of lamp, again, moved, taken off, and what the replies say.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

const STILL: &str = "kiln 1\nscene s\ntimeline fps=30 frames=0..59\nmesh b cube size=1\nmesh g plane size=6\n\
    obj Top mesh=g\nobj Bottle mesh=b pos=-0.1,0.02,0.16 scale=0.09,0.09,0.32\ncam Cam pos=0,-1.5,0.36 rot=82.8,0,0 lens=62\n\
    light Key area power=45 size=0.5 temp=3900 pos=1,-1.15,1.05\n";

struct S(PathBuf, Server);

impl S {
    fn new(name: &str, text: &str) -> S {
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pattern-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("r.kiln"), text).unwrap();
        let mut s = Server::new(Config::stub(d.clone(), 0));
        assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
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
    fn text(&self) -> String {
        std::fs::read_to_string(self.0.join("r.kiln")).unwrap()
    }
    fn line(&self, start: &str) -> String {
        let t = self.text();
        t.lines().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start}: {t}")).to_string()
    }
}

fn has(line: &str, words: &[&str]) {
    let have: Vec<&str> = line.split(' ').collect();
    for w in words {
        assert!(have.contains(w), "{w} in {line}");
    }
}

/// All lines but the one with the revision.
fn body(t: &str) -> Vec<&str> {
    t.lines().filter(|l| !l.starts_with("scene ")).collect()
}

#[test]
fn a_window_in_front_of_an_area_light() {
    let mut s = S::new("area", STILL);
    s.edit("light Key power=46");
    s.edit("light Key power=45");
    let before = s.text();
    let t = s.edit("light Key pattern=window aim=Bottle");
    assert!(t.contains("Key: window 0.68 x 0.8 m on Bottle, edges 2 cm; softer: size=0.006; pattern=none takes it off"), "{t}");
    assert!(!t.contains("floats") && !t.contains("out of frame"), "{t}");
    has(&s.line("light Key"), &["power=45", "size=0.00353", "temp=3900", "pos=1,-1.15,1.05", "rot=61,0,43.23"]);
    has(&s.line("obj Key_pattern"), &["parent=Key", "pos=0.0255,0,-0.2754", "scale=0.12,0.12,0.2754", "camera=false"]);
    has(&s.line("mat gobo_card"), &["base=0,0,0", "rough=1", "specular=0", "cull=true"]);
    // the same line again changes nothing
    let one = s.text();
    s.edit("light Key pattern=window aim=Bottle");
    assert_eq!(body(&s.text()), body(&one));
    s.edit("light Key pattern=window");
    assert_eq!(body(&s.text()), body(&one));
    // moved: fitted again, as high as before; softness stays
    s.edit("light Key size=0.005");
    let t = s.edit("light Key pos=0.5,-1.15,1.05 aim=Bottle");
    assert!(t.contains("window 0.68 x 0.8 m on Bottle, edges 2.83 cm; softer: size=0.0085"), "{t}");
    has(&s.line("light Key"), &["size=0.005"]);
    has(&s.line("obj Key_pattern"), &["pos=0.0255,0,-0.2382"]);
    // too wide for its card
    let t = s.edit("light Key size=0.5");
    assert!(t.contains("! Key size=0.5: washed out, light leaks past the window; size=0.00353"), "{t}");
    // another one, and off again
    let t = s.edit("light Key pattern=blinds,0.5");
    assert!(t.contains("blinds 0.57 x 0.5 m"), "{t}");
    assert_eq!(s.text().matches("mesh part_gobo").count(), 1);
    let t = s.edit("light Key pattern=none pos=1,-1.15,1.05 rot=0,0,0");
    assert!(t.contains("Key: pattern off, size=0.5 again"), "{t}");
    assert_eq!(body(&s.text()), body(&before));
}

#[test]
fn every_kind_of_lamp() {
    let mut s = S::new("kinds", STILL);
    // lamp and thing of the same edit; a spot whose cone is too narrow says so
    let t = s.edit("obj Mug mesh=b pos=1,0,0.05 scale=0.1,0.1,0.1\nlight Lamp spot power=90 cone=10 radius=0.1 pos=1,-1,1 pattern=window aim=Mug");
    assert!(t.contains("! the cone of Lamp cuts the window: cone="), "{t}");
    // W = 0.25 m, D = 1.379 m, radius half of 0.0044 W
    has(&s.line("light Lamp"), &["radius=0.000551"]);
    has(&s.line("obj Lamp_pattern"), &["scale=0.0375,0.0375,0.2069"]);
    // a small one keeps its lamp above a millimetre
    s.edit("light Lamp cone=40 pattern=window,0.1");
    has(&s.line("light Lamp"), &["radius=0.000673"]);
    has(&s.line("obj Lamp_pattern"), &["scale=0.035,0.035,0.4828"]);
    // a sun keeps its numbers and needs no place; its wall shades the other lamp, and that is said
    let t = s.edit("light Day sun strength=3 angle=0.9 rot=40,0,30 pattern=window aim=Bottle");
    assert!(t.contains("Day: window") && t.contains("% shaded by Day_pattern"), "{t}");
    has(&s.line("light Day"), &["rot=40,0,30"]);
    let card = s.line("obj Day_pattern");
    assert!(card.contains("scale=0.8,0.8,0.8") && s.text().contains("wall=flat"), "{card}");
    // nothing there to shine at
    let t = s.err("light Up area power=5 size=0.2 pos=0,0,3 rot=180,0,0 pattern=window");
    assert!(t.contains("Up points at nothing: light Up pattern=window aim=<thing>"), "{t}");
    let t = s.err("light Key pattern=curtain");
    assert!(t.contains("pattern=curtain: window, blinds, leaves or none"), "{t}");
    let t = s.err("light Key pattern=window aim=Nobody");
    assert!(t.contains("aim=Nobody"), "{t}");
}

#[test]
fn leaves_sway_and_go_with_their_lamp() {
    let mut s = S::new("leaves", STILL);
    s.edit("light Key power=46");
    s.edit("light Key power=45");
    let before = s.text();
    s.edit("light Key pattern=leaves aim=Bottle");
    has(&s.line("obj Key_pattern"), &["pos=0,0,-0.2754"]);
    has(&s.line("light Key"), &["size=0.00707"]);
    assert!(s.line("code Key_sway").contains("Key_pattern.rot.z = 1.5*sin(time*2.7)"));
    // still, and it stays so
    s.edit("rm Key_sway");
    s.edit("light Key pattern=leaves,1");
    assert!(!s.text().contains("Key_sway"));
    s.edit("light Key pattern=window");
    s.edit("light Key pattern=leaves");
    s.edit("rm Key");
    let t = s.text();
    assert!(!t.contains("gobo") && !t.contains("Key"), "{t}");
    s.edit("undo 6");
    assert_eq!(body(&s.text()), body(&before));
}

/// The line in the help runs as it stands.
#[test]
fn the_help_example_runs() {
    let mut s = S::new("help", STILL);
    let (t, _) = s.1.call("inspect", &json!({"what": "help", "sel": "light"}));
    let line = t.split('`').find(|l| l.starts_with("light Key pattern=")).unwrap_or_else(|| panic!("{t}")).to_string();
    assert!(s.edit(&line).contains("window 0.68 x 0.8 m on Bottle"));
}

/// The report of a light names what it lights, not its card; the view report does not miss anything behind it.
#[test]
fn reports_do_not_trip_over_the_card() {
    let mut s = S::new("reports", STILL);
    // the middle slat hangs on the lamp's axis
    s.edit("light Key pattern=blinds aim=Bottle\ncam Cam pos=1.4,-1.6,1.3 aim=Bottle");
    for what in ["light", "frame", "contacts", "all"] {
        let (t, e) = s.1.call("inspect", &json!({"what": what}));
        assert!(!e, "{what}: {t}");
        assert!(what != "light" || t.contains("-> Bottle"), "{t}");
        assert!(!t.contains("-> Key_pattern") && !t.contains("Key_pattern floats") && !t.contains("Key_pattern hides"), "{what}: {t}");
    }
}
