//! A render measures the exposure of a scene that sets none and never writes the scene; an edit does what it was asked
//! for (two reviews of p2/real1: the tests name their findings). Stub backends, CPU only.
use kiln_mcp::backend::{BackendError, Between, FrameReq, NativeMode, RenderBackend};
use kiln_mcp::{Config, Server};
use kiln_oracle::Image;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A room 40 times too dark by one lamp; nothing else to repair.
const ROOM: &str = "kiln 1
scene room
timeline fps=24 frames=1..96
render mode=pt res=960x640
world color=0,0,0
mat paint base=0.5,0.12,0.08 rough=0.5 x={\"jolteon_shader\":\"rough=0.3+0.3*noise(pos*3);base=base*(0.8+0.4*noise(pos))\"}
mesh ball sphere r=0.4 seg=128 rings=64
mesh plane plane size=12
obj Floor mesh=plane mat=paint
obj Ball mesh=ball mat=paint pos=0,0,0.4
light Key area power=1 size=1 pos=2,-3,3 rot=45,0,35
cam Cam lens=50 pos=0,-5,1.4 rot=78,0,0
";

/// A leaf that lets no light through.
const LEAF: &str = "kiln 1
scene s
render mode=pt res=640x360
# the client approved the light
world color=0.04,0.05,0.07
mat leaf base=0.1,0.4,0.08 rough=0.8 alpha=mask x={\"jolteon_shader\":\"base=base*(0.8+0.4*noise(pos))\"} # from the photo
mesh blade plane size=1.4
obj Leaf1 mesh=blade mat=leaf pos=0,0,0.8 rot=60,0,20
light Key sun strength=3 temp=5000 angle=2 rot=50,0,-50
cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0
";

/// Brightness 0..255 of a picture at an exposure and a frame, and whether a white card stands in it.
type Look = fn(f32, i32) -> f32;

struct Eye {
    look: Look,
    card: bool,
    ev: f32,
    seen: Seen,
}

/// Frame and exposure of every picture taken.
type Seen = Arc<Mutex<Vec<(i32, f32)>>>;

impl RenderBackend for Eye {
    fn backend(&self) -> String {
        "test".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "test".into()
    }
    fn sync(&mut self, s: &kiln_ir::Scene, _: &Path) -> Result<(), BackendError> {
        self.ev = s.render.exposure;
        Ok(())
    }
    fn frame(&mut self, f: i32, r: &FrameReq) -> Result<Image, BackendError> {
        self.seen.lock().unwrap().push((f, self.ev));
        let v = (self.look)(self.ev, f).clamp(0.0, 255.0) as u8;
        let n = (r.w * r.h) as usize;
        let mut rgba = [v, v, v, 255].repeat(n);
        if self.card {
            rgba[..n / 40 * 4].fill(255);
        }
        Ok(Image {
            w: r.w,
            h: r.h,
            rgba,
        })
    }
    fn video(
        &mut self,
        _: &[i32],
        _: f32,
        _: &dyn Fn(i32) -> FrameReq,
        _: &Path,
        _: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        _: &mut Between,
    ) -> Result<(), BackendError> {
        unreachable!("stills only")
    }
}

/// 5 of 255 at 0 stops: too dark to read, the same at every frame.
fn dark(ev: f32, _: i32) -> f32 {
    5.0 * 2f32.powf(ev)
}

fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiln_repairs_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (f, t) in files {
        std::fs::write(dir.join(f), t).unwrap();
    }
    dir
}

fn stub(dir: &Path) -> Config {
    let mut c = Config::stub(dir.into(), 0);
    c.looks = true;
    // no downloads, and nothing in the cache
    c.assets.cache = dir.join("cache");
    c.assets.net = kiln_mcp::assets::Net::Off;
    c
}

fn start(c: Config) -> Server {
    let mut s = Server::new(c);
    ask(&mut s, "scene", json!({"open": "s.kiln"}));
    s
}

/// A server whose pictures are `look`, and what it took.
fn eye(dir: &Path, look: Look, card: bool) -> (Server, Seen) {
    let seen = Arc::new(Mutex::new(vec![]));
    let mut c = stub(dir);
    let s = seen.clone();
    c.render = Box::new(move || {
        Ok(Box::new(Eye {
            look,
            card,
            ev: 0.0,
            seen: s.clone(),
        }) as _)
    });
    (start(c), seen)
}

fn ask(s: &mut Server, tool: &str, a: Value) -> String {
    let (t, err) = s.call(tool, &a);
    assert!(!err, "{a}: {t}");
    t
}

fn still(s: &mut Server, mode: &str) -> String {
    ask(
        s,
        "render",
        json!({"mode": mode, "frames": "1", "out": "a.png", "wait": true}),
    )
}

fn list(s: &mut Server) -> String {
    ask(s, "inspect", json!({"what": "realism"}))
}

fn read(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("s.kiln")).unwrap()
}

/// Finding 1: a small spot in a dark room leaves most of the picture without light. The fix makes the lamp brighter,
/// it does not switch it off, and a render does not open the exposure of a picture that can be read.
#[test]
fn a_spot_in_a_dark_room_is_not_switched_off() {
    let spot = ROOM.replace(
        "light Key area power=1 size=1 pos=2,-3,3 rot=45,0,35",
        "light Spot spot power=1 cone=20 pos=0,0,4",
    );
    let dir = folder("spot", &[("s.kiln", &spot)]);
    let (mut s, _) = eye(&dir, |ev, _| 60.0 * 2f32.powf(ev), true);
    let t = still(&mut s, "pt");
    assert!(!t.contains("exposure") && read(&dir) == spot, "{t}");
    let (mut s, _) = eye(&dir, dark, false);
    let l = list(&mut s);
    assert!(
        l.contains("light-level Spot") && !l.contains("power=0"),
        "{l}"
    );
    ask(&mut s, "edit", json!({"kiln": "fix=light-level"}));
    let power = |t: &str| -> f32 {
        let at = t.find("light Spot ").unwrap();
        let x = t[at..].split("power=").nth(1).unwrap();
        x.split_whitespace().next().unwrap().parse().unwrap()
    };
    assert!(power(&read(&dir)) > 1.0, "{}", read(&dir));
    assert!(!list(&mut s).contains("no light at all"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A render writes no scene file: not what looks fake, not the exposure it measures, not over what somebody wrote since
/// (second check: old-2, 3, 5, 9, 31, 35, 36, 37 and the edit during a measurement), whatever the call.
#[test]
fn a_render_never_writes_the_scene() {
    for text in [LEAF, ROOM] {
        let dir = folder("file", &[("s.kiln", text)]);
        let (mut s, _) = eye(&dir, dark, false);
        let mine = format!(
            "{text}# mine\nobj MineByHand mesh=plane2 pos=9,9,1\nmesh plane2 plane size=1\n"
        );
        std::fs::write(dir.join("s.kiln"), &mine).unwrap();
        for mode in ["fast", "pt", "blender"] {
            for _ in 0..2 {
                let t = still(&mut s, mode);
                assert!(t.contains("a.png") && !t.contains("fixed"), "{t}");
                assert_eq!(read(&dir), mine, "{mode}");
            }
        }
        // renamed by hand: it does not come back
        std::fs::rename(dir.join("s.kiln"), dir.join("final.kiln")).unwrap();
        still(&mut s, "fast");
        assert!(!dir.join("s.kiln").exists());
        std::fs::rename(dir.join("final.kiln"), dir.join("s.kiln")).unwrap();
        // the check of an edit writes the edit and nothing else
        let t = ask(
            &mut s,
            "edit",
            json!({"kiln": "cam Cam lens=45", "check": "blender"}),
        );
        assert!(t.contains("check "), "{t}");
        let now = read(&dir);
        assert!(
            !now.contains("translucency") && !now.contains("exposure"),
            "{now}"
        );
        let left: Vec<_> = std::fs::read_dir(dir.join(".kiln"))
            .unwrap()
            .flatten()
            .collect();
        assert!(!left
            .iter()
            .any(|f| f.file_name().to_string_lossy().starts_with("repaired_")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Findings 8 and 13: one exposure for the whole film, measured at three frames, whichever frame and mode are asked;
/// it is in the picture and named with the line that keeps it. When none fits all of the film, none is set.
#[test]
fn one_exposure_has_to_fit_the_whole_film() {
    let moves = format!("{ROOM}clip M\ntrack M Ball.rot linear 1:0,0,0 96:0,0,90\n");
    let exposed = |name: &str, text: &str, look: Look| {
        let dir = folder(name, &[("s.kiln", text)]);
        let (mut s, seen) = eye(&dir, look, false);
        let t = still(&mut s, "pt");
        let (last, frames) = {
            let v = seen.lock().unwrap();
            (v[v.len() - 1].1, v.iter().map(|x| x.0).collect::<Vec<_>>())
        };
        // the next one is not measured again, and says the same of an exposure
        let n = frames.len();
        let t2 = still(&mut s, "fast");
        let v = seen.lock().unwrap().clone();
        assert_eq!((v.len(), v[n].1), (n + 1, last), "{t2}");
        assert_eq!(t2.contains("set by the camera"), last != 0.0, "{t2}");
        assert_eq!(read(&dir), text);
        std::fs::remove_dir_all(&dir).unwrap();
        (last, t, frames)
    };
    let (ev, t, seen) = exposed("film", &moves, dark);
    assert!(
        ev == 1.5 && t.contains("exposure 1.5 set by the camera"),
        "{ev} {t}"
    );
    assert!(
        t.contains("`render exposure=1.5` keeps it") && !t.contains("fake: light"),
        "{t}"
    );
    for f in [1, 48, 96] {
        assert!(seen.contains(&f), "{f} in {seen:?}");
    }
    const NONE: &str = "changes by more than a stop over the film";
    // the light says the same everywhere, the pictures do not: the second half is bright
    let half = |ev, f| dark(ev, f) * if f > 60 { 40.0 } else { 1.0 };
    let (ev, t, _) = exposed("half", &moves, half);
    assert!(
        ev == 0.0 && t.contains(NONE) && t.contains("fix=light-level"),
        "{t}"
    );
    // the lamp comes close at the end: over a stop apart, so no picture is needed to know
    let lamp = format!("{ROOM}clip M\ntrack M Key.pos linear 1:2,-3,3 60:2,-3,3 96:0.6,-1,1\n");
    let (ev, t, seen) = exposed("near", &lamp, dark);
    assert!(ev == 0.0 && t.contains(NONE) && seen.len() == 1, "{t}");
    // black at the first frame, readable when the light is on
    let on = |ev: f32, f: i32| if f < 20 { 0.0 } else { 60.0 * 2f32.powf(ev) };
    let fade = format!("{ROOM}clip M\ntrack M Key.power linear 1:0 24:2 96:2\n");
    let (ev, t, _) = exposed("fade", &fade, on);
    assert!(ev == 0.0, "{t}");
}

/// Finding 10: a lamp dimmed by keys is not changed by a number on its line. The fix offered works, once.
#[test]
fn a_keyed_lamp_is_left_to_its_keys() {
    let fade = format!("{ROOM}clip M\ntrack M Key.power linear 1:0 24:2 96:2\n");
    let dir = folder("keyed", &[("s.kiln", &fade)]);
    let (mut s, _) = eye(&dir, dark, false);
    let l = list(&mut s);
    assert!(
        l.contains("light-level Key")
            && l.contains("track M Key.power")
            && !l.contains("light Key power"),
        "{l}"
    );
    ask(&mut s, "edit", json!({"kiln": "fix=light-level"}));
    assert!(read(&dir).contains("power=1 ") && !read(&dir).contains("exposure="));
    assert!(!list(&mut s).contains("light-level"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Findings 9 and 35: a render behind a running job answers at once; its exposure is measured when its turn comes.
#[test]
fn nothing_waits_for_a_running_job() {
    let dir = folder("busy", &[("s.kiln", ROOM)]);
    let mut c = Config::stub(dir.clone(), 1500);
    c.looks = true;
    let mut s = start(c);
    ask(
        &mut s,
        "render",
        json!({"mode": "pt", "frames": "1..3", "out": "a.mp4"}),
    );
    let at = std::time::Instant::now();
    let t = ask(
        &mut s,
        "render",
        json!({"mode": "pt", "frames": "3", "out": "b.png"}),
    );
    assert!(at.elapsed().as_secs_f32() < 1.0, "{:?}: {t}", at.elapsed());
    assert!(t.starts_with("job 2 "), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 11: a white card beside the dark stops the search, and that does not make the picture readable.
#[test]
fn dark_beside_a_white_card_is_still_dark() {
    let dir = folder("card", &[("s.kiln", ROOM)]);
    let (mut s, _) = eye(&dir, dark, true);
    let t = still(&mut s, "pt");
    assert!(t.contains("no exposure helps: edit fix=light-level"), "{t}");
    assert!(
        !still(&mut s, "pt").contains("no exposure helps"),
        "said once"
    );
    assert!(list(&mut s).contains("light-level"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The picture decides, not the estimate: with an exposure of the scene's own that makes it readable the light is no
/// fault. One that is not enough is named, once, and stays, 0 too.
#[test]
fn an_exposure_that_is_enough_ends_the_matter() {
    for (own, enough) in [("3", true), ("1.5", true), ("0.5", false), ("0", false)] {
        let dir = folder("enough", &[("s.kiln", ROOM)]);
        let (mut s, seen) = eye(&dir, dark, false);
        still(&mut s, "pt");
        ask(
            &mut s,
            "edit",
            json!({"kiln": format!("render exposure={own}")}),
        );
        assert!(
            read(&dir).contains(&format!("exposure={own}")),
            "{}",
            read(&dir)
        );
        let t = still(&mut s, "pt");
        assert!(!t.contains("set by the camera"), "{t}");
        assert_eq!(
            t.contains("scene's own exposure: edit fix=light-level"),
            !enough,
            "{own}: {t}"
        );
        assert_eq!(list(&mut s).contains("light-level"), !enough, "{own}");
        // another edit of the line keeps the 0
        ask(
            &mut s,
            "edit",
            json!({"kiln": "render shutter=0.4; cam Cam pos=0,-6,1.8"}),
        );
        let t = still(&mut s, "pt");
        assert!(
            !t.contains("light-level") && !t.contains("set by"),
            "{own}: {t}"
        );
        let v = seen.lock().unwrap();
        assert_eq!(v[v.len() - 1].1, own.parse::<f32>().unwrap());
        drop(v);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    // `auto` gives it back to the camera
    let dir = folder(
        "auto",
        &[("s.kiln", &ROOM.replace("render ", "render exposure=0 "))],
    );
    let (mut s, _) = eye(&dir, dark, false);
    ask(&mut s, "edit", json!({"kiln": "render exposure=auto"}));
    assert!(still(&mut s, "pt").contains("exposure 1.5 set by the camera"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 28: a picture that could be read says nothing about the scene after its next change.
#[test]
fn readable_is_said_of_one_scene_only() {
    let text = format!("{ROOM}clip M\ntrack M Ball.rot linear 1:0,0,0 96:0,0,90\n");
    let dir = folder("note", &[("s.kiln", &text)]);
    let (mut s, _) = eye(&dir, |ev, _| 60.0 * 2f32.powf(ev), false);
    let t = still(&mut s, "pt");
    assert!(!t.contains("light-level") && !t.contains("exposure"), "{t}");
    assert!(!list(&mut s).contains("light-level"), "it can be read");
    ask(&mut s, "edit", json!({"kiln": "cam Cam pos=0,-7,1.8"}));
    assert!(list(&mut s).contains("light-level"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A film that other machines render gets the same value.
#[test]
fn a_film_on_several_hosts_gets_the_same_exposure() {
    let dir = folder("hosts", &[("s.kiln", ROOM)]);
    let (mut s, _) = eye(&dir, dark, false);
    let (ev, said) = s.film_exposure(None);
    assert!(ev == Some(1.5) && said.contains("exposure 1.5"), "{said}");
    assert_eq!(read(&dir), ROOM);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 14: a material a `code` block makes has no line to change, and does not keep the others from theirs.
#[test]
fn a_material_made_by_code_does_not_stop_the_others() {
    let text = LEAF.replace(
        "mesh blade",
        "code Ground {\n  m = mat(Lacquer, base=[0.4, 0.2, 0.1], rough=0.4)\n  box(size=[12, 12, 0.1], pos=[0, 0, -0.05], mat=m)\n}\nmesh blade",
    );
    let dir = folder("code", &[("s.kiln", &text)]);
    let mut s = start(stub(&dir));
    let t = still(&mut s, "fast");
    assert!(t.contains("(edit mat leaf translucency=0.4)"), "{t}");
    let l = list(&mut s);
    assert!(!l.contains("Lacquer"), "{l}");
    ask(&mut s, "edit", json!({"kiln": "fix=all"}));
    assert!(read(&dir).contains("translucency=0.4"), "{l}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Findings 29 and new-17: a render says nothing that the pictures of its own mode do not show.
#[test]
fn a_blender_render_names_no_surface_programs() {
    for (mode, says) in [("blender", false), ("pt", true)] {
        let dir = folder("mode", &[("s.kiln", FLAT)]);
        let mut s = start(stub(&dir));
        let t: String = (0..4).map(|_| still(&mut s, mode)).collect();
        assert_eq!(t.contains("fake: flat-"), says, "{mode}: {t}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Finding 30: `night` in the name is a decision in capitals too, and a nightstand is furniture.
#[test]
fn names_say_dark_in_whole_words() {
    for (name, dark) in [
        ("night_room", true),
        ("NIGHT_ROOM", true),
        ("MoonlitLake", true),
        ("low_key", true),
        ("Nightstand", false),
        ("Moonstone", false),
        ("Knight", false),
    ] {
        let dir = folder(
            "name",
            &[(
                "s.kiln",
                &ROOM.replace("scene room", &format!("scene {name}")),
            )],
        );
        let mut s = start(stub(&dir));
        let l = list(&mut s);
        assert_eq!(!l.contains("light-level"), dark, "{name}: {l}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Findings 32, 39 and 42: the list belongs to the scene it was made for.
#[test]
fn another_scene_starts_without_a_list() {
    let other = LEAF
        .replace("scene s", "scene t")
        .replace("rough=0.8", "rough=0.7");
    let dir = folder("open", &[("s.kiln", LEAF), ("t.kiln", &other)]);
    let mut s = start(stub(&dir));
    list(&mut s);
    let first = |t: &str| {
        t.lines()
            .find(|l| l.starts_with("fake: "))
            .map(String::from)
    };
    let off = json!({"mode": "fast", "out": "a.png"});
    let named = first(&ask(&mut s, "render", off.clone()));
    ask(&mut s, "scene", json!({"open": "t.kiln"}));
    let (t, err) = s.call("edit", &json!({"kiln": "fix=1"}));
    assert!(err && t.contains("no list to pick from"), "{t}");
    let t = ask(&mut s, "render", off.clone());
    let mut fresh = Server::new(stub(&dir));
    ask(&mut fresh, "scene", json!({"open": "t.kiln"}));
    assert_eq!(
        first(&t),
        first(&ask(&mut fresh, "render", off)),
        "{named:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A floor of one colour and one gloss, and two more things to say about it.
const FLAT: &str = "kiln 1
scene s
render mode=pt res=640x360
world color=0.04,0.05,0.07
mat floor base=0.35,0.3,0.25 rough=0.6
mat red base=0.5,0.1,0.08 rough=0.3
mesh plane plane size=12
mesh ball sphere r=0.4 seg=128 rings=64
obj Floor mesh=plane mat=floor
obj Ball mesh=ball mat=red pos=0,0,0.4
light Key sun strength=3 temp=5000 angle=2 rot=50,0,-50
cam Cam lens=50 pos=0.5,-6,2 rot=76,0,0
";

fn number(list: &str, rule: &str) -> usize {
    let l = list.lines().find(|l| l.contains(&format!(" {rule} ")));
    let l = l.unwrap_or_else(|| panic!("no {rule} in {list}"));
    l.split_whitespace().next().unwrap().parse().unwrap()
}

/// Findings 15 and 41: one fix or ignore per line means the same as all of them in one.
#[test]
fn a_line_each_is_as_good_as_a_list() {
    let mut files = vec![];
    for lines in [false, true] {
        let dir = folder("lines", &[("s.kiln", FLAT)]);
        let mut s = start(stub(&dir));
        let l = list(&mut s);
        let (a, b) = (number(&l, "flat-colour"), number(&l, "flat-rough"));
        let k = match lines {
            true => format!("fix={a}\nobj Ball rot=0,0,5\nfix={b}"),
            false => format!("fix={a},{b}\nobj Ball rot=0,0,5"),
        };
        let t = ask(&mut s, "edit", json!({ "kiln": k }));
        assert!(
            t.contains("flat-colour:floor") && t.contains("flat-rough:floor"),
            "{t}"
        );
        let f = read(&dir);
        let m = f.lines().find(|l| l.starts_with("mat floor ")).unwrap();
        assert!(m.contains("vary=1") && m.contains("base=base*"), "{m}");
        files.push(f);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert_eq!(files[0], files[1]);

    let dir = folder("ignore", &[("s.kiln", FLAT)]);
    let mut s = start(stub(&dir));
    let l = list(&mut s);
    let (a, b) = (number(&l, "flat-colour"), number(&l, "flat-rough"));
    ask(
        &mut s,
        "edit",
        json!({"kiln": format!("ignore={a}\nignore={b}")}),
    );
    let l = list(&mut s);
    assert!(
        !l.contains("flat-colour") && !l.contains("flat-rough"),
        "{l}"
    );
    assert!(l.contains("2 ignored") || read(&dir).contains("flat-colour:floor,flat-rough:floor"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 43: `ignore=` or `fix=` beside a code block with a comment in it.
#[test]
fn picks_stand_beside_a_code_block() {
    let dir = folder("block", &[("s.kiln", FLAT)]);
    let mut s = start(stub(&dir));
    list(&mut s);
    let k = "ignore=facets\ncode Row {\n  // posts\n  for i in 0..3 { box(pos=[i, 0, 1]) }\n}\nmat red rough=0.35\nworld strength=0.9";
    ask(&mut s, "edit", json!({ "kiln": k }));
    let f = read(&dir);
    assert!(
        f.contains("  // posts\n") && f.contains("rough=0.35") && f.contains("strength=0.9"),
        "{f}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 44: a mistake is reported at the line the agent wrote it on.
#[test]
fn mistakes_keep_their_line() {
    let dir = folder("line", &[("s.kiln", FLAT)]);
    let mut s = start(stub(&dir));
    list(&mut s);
    for k in [
        "fix=1,2\nobj Ball bogus=1",
        "add look=clay\nobj Ball bogus=1",
        "ignore=1\nobj Ball bogus=1",
    ] {
        let (t, err) = s.call("edit", &json!({ "kiln": k }));
        assert!(
            err && t.starts_with("not in yet: 1 of 2 lines are good, held") && t.contains(" at 2:") && t.contains("bogus"),
            "{k}: {t}"
        );
        assert!(!read(&dir).contains("bogus"), "{k}");
        let (t, err) = s.call("edit", &json!({"kiln": "undo"}));
        assert!(!err && read(&dir) == FLAT, "{k}: {t}");
        list(&mut s);
    }
    assert_eq!(read(&dir), FLAT);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 6, second case: a fix that another one of the same edit would write over is named, not claimed.
#[test]
fn a_fix_written_over_by_another_is_not_claimed() {
    let k: Vec<String> = (0..12)
        .map(|i| {
            let (x, z) = (0.3 * (i as f32 * 0.5).sin(), if i == 6 { 1.6 } else { 0.4 });
            format!("{}:{x},-0.3,{z}", 1 + i * 3)
        })
        .collect();
    let text = format!(
        "{}clip Move\ntrack Move Ball.pos linear {}\n",
        FLAT.replace("world", "timeline fps=24 frames=1..48\nworld"),
        k.join(" ")
    );
    let dir = folder("same", &[("s.kiln", &text)]);
    let mut s = start(stub(&dir));
    let l = list(&mut s);
    assert!(
        l.contains("speed-jump Ball") && l.contains("linear-keys Ball"),
        "{l}"
    );
    let both = json!({"kiln": "fix=speed-jump,linear-keys"});
    let t = ask(&mut s, "edit", both.clone());
    let left = t.split("not applied, another fix changes the same").nth(1);
    assert!(left.is_some_and(|x| x.contains("linear-keys:Ball")), "{t}");
    assert!(
        !read(&dir).contains(" 19:"),
        "the glitch is gone: {}",
        read(&dir)
    );
    ask(&mut s, "edit", both);
    let l = list(&mut s);
    assert!(
        !l.contains("speed-jump") && !l.contains("linear-keys"),
        "{l}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 45: a Blender render says that it leaves the surface programs out.
#[test]
fn blender_says_what_it_leaves_out() {
    let dir = folder("drops", &[("s.kiln", LEAF)]);
    let mut s = start(stub(&dir));
    let t = still(&mut s, "blender");
    assert!(
        t.contains("drops: colour and gloss patterns on 1 mat"),
        "{t}"
    );
    assert!(!still(&mut s, "pt").contains("patterns"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// new-3, new-4, new-20 and the sceptic: `fix=all` takes small numbers only, whatever stands beside it; what the same
/// edit ignores stays; a comment is a comment, and a word that is no rule is an error.
#[test]
fn fix_all_does_not_guess() {
    let chair = "mat Cloth base=0.3,0.35,0.4 rough=0.9\nmesh Slab cube size=1\nobj Chair_Seat mesh=Slab mat=Cloth pos=0,-1,0.45 scale=0.45,0.45,0.05\nobj Chair_Back mesh=Slab mat=Cloth pos=0,-0.8,0.7 scale=0.45,0.05,0.5\nobj Chair_Base mesh=Slab mat=Cloth pos=0,-1,0.21 scale=0.4,0.4,0.42\n";
    let blade = "mat leaf base=0.1,0.4,0.08 rough=0.8 alpha=mask\nmesh blade plane size=0.8\nobj Leaf1 mesh=blade mat=leaf pos=1.4,0,0.8 rot=60,0,20\n";
    let text = format!("{FLAT}{blade}{chair}");
    let open = || {
        let dir = folder("all", &[("s.kiln", &text)]);
        let mut s = start(stub(&dir));
        let l = list(&mut s);
        (dir, s, l)
    };
    let (dir, mut s, l) = open();
    let (swap, leaf) = (number(&l, "simple-object"), number(&l, "dark-leaves"));
    let rough = number(&l, "flat-rough");
    let t = ask(
        &mut s,
        "edit",
        json!({"kiln": format!("fix=all  # repair it\nfix={rough}")}),
    );
    let f = read(&dir);
    assert!(
        f.contains("translucency=0.4") && f.contains("Chair_Back") && f.contains("vary=1"),
        "{t}\n{f}"
    );
    assert!(
        t.contains("left for you: ") && t.contains(&format!("fix={swap} (swaps Chair_")),
        "{t}"
    );
    assert!(
        !t.contains(&format!("fix={rough} (")) && !t.contains("no longer"),
        "{t}"
    );

    for k in [
        format!("ignore={leaf}\nfix=all"),
        "fix=all\nignore=dark-leaves".into(),
        format!("fix=dark-leaves,all,{rough}\nignore={leaf}"),
    ] {
        let (dir, mut s, _) = open();
        let t = ask(&mut s, "edit", json!({"kiln": k}));
        assert!(
            !read(&dir).contains("translucency") && !t.contains("fixed: dark"),
            "{k}: {t}"
        );
        assert!(read(&dir).contains("check_ignore"), "{k}: {t}");
    }
    let (dir, mut s, _) = open();
    for (k, why) in [
        (
            format!("fix={leaf}\nignore={leaf}"),
            "in fix= and in ignore=",
        ),
        ("fix=all,please".into(), "please: no such rule"),
        ("ignore=leafs".into(), "leafs: no such rule"),
        (
            format!("fix={swap}"),
            &*format!("asked for by fix={swap}, simple-object:"),
        ),
    ] {
        let (t, err) = s.call("edit", &json!({"kiln": k}));
        assert!(err && t.contains(why), "{k}: {t}");
        assert_eq!(read(&dir), text, "{k}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
