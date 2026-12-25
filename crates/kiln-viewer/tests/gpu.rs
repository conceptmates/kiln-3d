//! GPU integration test: a tiny scene in a resident session; render, orbit, timeline, live edits (in place,
//! parse error, forced reload), pt, and a headless script run. Passes with a note when there is no GPU, unless
//! `KILN_REQUIRE_GPU=1`. Run it on an otherwise idle GPU.

use kiln_render::Mode;
use kiln_viewer::viewer::edit_file;
use kiln_viewer::{EditReport, Options, Viewer};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SCENE: &str = "kiln 1
scene t
timeline fps=30 frames=0..9
mat red base=0.8,0.1,0.1 rough=0.5
mesh box cube size=1 mat=red
mesh small cube size=0.5
light Sun sun strength=3 rot=-45,0,30
obj A mesh=box pos=0,0,0.5
obj B mesh=small pos=1.5,0,0.25
cam C lens=50 pos=0,-6,1.5 rot=80,0,0
";

fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("kiln-viewer-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn open(p: &Path, o: &Options) -> Option<Viewer> {
    let required = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    match Viewer::open(p, o) {
        Ok(v) => Some(v),
        Err(e) if e.code == "E_NO_GPU" && !required => {
            kiln_skip::skip(format!("{e}"));
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn wait_reload(v: &mut Viewer) -> EditReport {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        if let Some(r) = v.poll_file().unwrap() {
            return r;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("no live reload within 5 s");
}

fn mean_rgb(rgba: &[u8]) -> [f64; 3] {
    let mut s = [0f64; 3];
    for p in rgba.as_chunks::<4>().0 {
        for k in 0..3 {
            s[k] += f64::from(p[k]);
        }
    }
    let n = (rgba.len() / 4) as f64;
    [s[0] / n, s[1] / n, s[2] / n]
}

fn mad(a: &[u8], b: &[u8]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| f64::from(x.abs_diff(*y)))
        .sum::<f64>()
        / a.len() as f64
}

#[test]
fn view_orbit_scrub_and_live_edits() {
    let d = dir("view");
    let p = d.join("t.kiln");
    std::fs::write(&p, SCENE).unwrap();
    let o = Options {
        width: 160,
        height: 90,
        pt_spp: 4,
        ..Options::default()
    };
    let Some(mut v) = open(&p, &o) else { return };
    assert!(v.load_ms() > 0.0 && !v.device().is_empty());
    assert_eq!((v.timeline().start, v.timeline().end), (0, 9));
    assert!(v.needs_render() && v.changed());
    let f0 = v.render().unwrap();
    assert!(!v.changed());
    assert_eq!((f0.width, f0.height), (160, 90));

    // Orbit 90 degrees: a different picture on the viewer camera; back on the scene camera: the first one.
    v.rotate(std::f64::consts::FRAC_PI_2, 0.0);
    assert!(v.viewer_cam());
    let f1 = v.render().unwrap();
    let d01 = mad(&f0.rgba, &f1.rgba);
    assert!(d01 > 1.0, "orbit did not change the picture ({d01})");
    v.set_viewer_cam(false);
    let f2 = v.render().unwrap();
    assert!(mad(&f0.rgba, &f2.rgba) < 1.0, "scene camera not restored");
    v.pan(10.0, 0.0);
    v.zoom(0.5);
    v.home();
    assert!(v.viewer_cam());
    v.render().unwrap();

    // Timeline.
    v.set_frame(5);
    assert_eq!(v.frame(), 5);
    v.step(100);
    assert_eq!(v.frame(), 9);
    v.advance();
    assert_eq!(v.frame(), 0);

    // Live edits through the watcher: a material colour and a move apply in place.
    v.set_viewer_cam(false);
    let red = mean_rgb(&v.render().unwrap().rgba);
    v.watch(None);
    edit_file(&p, "base=0.8,0.1,0.1", "base=0.1,0.1,0.8").unwrap();
    let r = wait_reload(&mut v);
    assert_eq!(
        (r.changes.as_str(), r.reloaded, r.incremental),
        ("mat red", false, 1),
        "{r:?}"
    );
    assert_eq!(v.rev(), 1);
    let blue = mean_rgb(&v.render().unwrap().rgba);
    assert!(
        blue[2] - blue[0] > red[2] - red[0] + 1.0,
        "{red:?} -> {blue:?}"
    );
    let shown = v.shown().unwrap();
    assert!(shown.save_to_pixels_ms.is_some() && shown.detect_to_pixels_ms.is_some());
    assert!(v.shown().is_none());
    edit_file(
        &p,
        "obj A mesh=box pos=0,0,0.5",
        "obj A mesh=box pos=0.6,0,0.5",
    )
    .unwrap();
    let r = wait_reload(&mut v);
    assert_eq!((r.changes.as_str(), r.reloaded), ("move A", false), "{r:?}");
    assert_eq!(v.edits(), 2);

    // A broken save keeps the last good revision; fixing it clears the error.
    edit_file(&p, "scene t\n", "scene t\nnonsense here\n").unwrap();
    let r = wait_reload(&mut v);
    assert!(
        r.error.as_deref().is_some_and(|e| e.starts_with("E_PARSE")),
        "{r:?}"
    );
    assert_eq!(v.rev(), 2);
    v.render().unwrap();
    edit_file(&p, "nonsense here\n", "").unwrap();
    let r = wait_reload(&mut v);
    assert!(r.error.is_none() && r.count == 0, "{r:?}");

    // Forced reload re-uploads; the scene camera still follows set_frame.
    let r = v.reload(true).unwrap().unwrap();
    assert!(r.reloaded, "{r:?}");
    v.render().unwrap();

    // pt, size and the HUD.
    v.set_mode(Mode::Pt, Some(4));
    v.set_size(80, 44);
    assert_eq!(v.size(), (80, 44));
    let fp = v.render().unwrap();
    assert_eq!((fp.label.spp, fp.width), (4, 80));
    assert!(!v.needs_render());
    let h = v.hud(1.0, 60.0, false);
    assert!(h[0].starts_with("pt 4/4 spp 80x44"), "{h:?}");
    assert_eq!(v.mode(), Mode::Pt);
    assert_eq!(v.scene().objects.len(), 4);
}

#[test]
fn headless_script_dumps_pngs() {
    let d = dir("script");
    let p = d.join("t.kiln");
    std::fs::write(&p, SCENE).unwrap();
    let steps = d.join("steps.txt");
    std::fs::write(
        &steps,
        "size 96 54\nshot start\norbit 90\nspin 30 3\nframe 4\nedit \"base=0.8,0.1,0.1\" \"base=0.1,0.8,0.1\"\nwait 5\nmode pt 2\n",
    )
    .unwrap();
    let out = d.join("out");
    let args = kiln_viewer::cli::parse_args(
        [
            p.to_str().unwrap(),
            "--script",
            steps.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--hud",
            "--log",
            d.join("log.jsonl").to_str().unwrap(),
        ]
        .map(String::from),
    )
    .unwrap();
    let required = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    let s = match kiln_viewer::run::headless(&args) {
        Ok(s) => s,
        Err(e) if e.code == "E_NO_GPU" && !required => return kiln_skip::skip(format!("{e}")),
        Err(e) => panic!("{e}"),
    };
    let mut names: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "03_orbit.png",
            "04_spin.png",
            "05_frame.png",
            "06_edit.png",
            "08_mode.png",
            "start.png"
        ]
    );
    assert_eq!(s.frames.len(), 8);
    assert_eq!(s.edits.len(), 1);
    let log = std::fs::read_to_string(d.join("log.jsonl")).unwrap();
    assert_eq!(
        log.lines().filter(|l| l.contains("\"t\":\"edit\"")).count(),
        1
    );
    // Once mode.
    let once = d.join("once.png");
    let a = kiln_viewer::cli::parse_args(
        [
            p.to_str().unwrap(),
            "--once",
            "--out",
            once.to_str().unwrap(),
            "--res",
            "64x36",
        ]
        .map(String::from),
    )
    .unwrap();
    kiln_viewer::run::headless(&a).unwrap();
    assert!(std::fs::metadata(&once).unwrap().len() > 100);
}

#[test]
fn click_drag_and_undo() {
    let d = dir("edit");
    let p = d.join("t.kiln");
    let src = SCENE.replace(
        "obj A mesh=box pos=0,0,0.5",
        "obj A mesh=box pos=0,0,0.5 # mine",
    );
    std::fs::write(&p, &src).unwrap();
    let o = Options {
        width: 160,
        height: 90,
        ..Options::default()
    };
    let Some(mut v) = open(&p, &o) else { return };
    let before = v.render().unwrap();
    assert!(v.marks().is_empty() && !v.grab([80.0, 45.0]).unwrap());
    assert_eq!(v.click([80.0, 45.0]).unwrap().as_deref(), Some("A"));
    assert_eq!(v.marks().len(), 12);

    // the picture follows the drag, the file does not; letting go of it puts everything back
    assert!(v.grab([80.0, 45.0]).unwrap());
    v.drag_to([110.0, 45.0], false).unwrap();
    let moved = v.render().unwrap();
    assert!(mad(&before.rgba, &moved.rgba) > 1.0);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), src);
    v.release(false).unwrap();
    assert!(mad(&before.rgba, &v.render().unwrap().rgba) < 1.0);

    // dropped: one line changed, the comment kept, the same picture as during the drag
    assert!(v.grab([80.0, 45.0]).unwrap());
    v.drag_to([110.0, 45.0], false).unwrap();
    assert!(v.release(true).unwrap().unwrap().starts_with("obj A pos="));
    let now = std::fs::read_to_string(&p).unwrap();
    assert!(now.contains("# mine") && now != src, "{now}");
    assert!(mad(&moved.rgba, &v.render().unwrap().rgba) < 1.0);
    let at = v
        .scene()
        .objects
        .iter()
        .find(|o| o.name == "A")
        .unwrap()
        .xf
        .pos[0];
    assert!(at > 0.1);
    let hud = v.hud(1.0, 60.0, false);
    let here = hud.iter().find(|l| l.starts_with("move: obj A")).unwrap();
    assert!(
        !here.contains("pos=0,"),
        "the place before the move: {here}"
    );

    // undo and redo, also from the viewer camera
    v.undo(false).unwrap().unwrap();
    assert!(mad(&before.rgba, &v.render().unwrap().rgba) < 1.0);
    v.home();
    assert_eq!(v.click([80.0, 45.0]).unwrap().as_deref(), Some("A"));
    v.undo(true).unwrap().unwrap();
    assert!(v.deselect() && v.marks().is_empty());
    assert!(v.select("Nobody").is_err());
}

#[test]
fn sliders_and_keys() {
    let d = dir("sliders");
    let p = d.join("t.kiln");
    std::fs::write(&p, SCENE).unwrap();
    let o = Options {
        width: 160,
        height: 90,
        ..Options::default()
    };
    let Some(mut v) = open(&p, &o) else { return };
    let red = mean_rgb(&v.render().unwrap().rgba);
    assert!(v.sliders().is_empty() && v.slide("red", 0.0).is_err());

    // the picture follows the slider, the file does not; Esc puts it back
    v.select("A").unwrap();
    v.slide("red", 0.0).unwrap();
    let dark = mean_rgb(&v.render().unwrap().rgba);
    assert!(red[0] > dark[0] + 1.0, "{red:?} -> {dark:?}");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), SCENE);
    v.slid(false).unwrap();
    assert!((mean_rgb(&v.render().unwrap().rgba)[0] - red[0]).abs() < 0.5);

    // let go: one line
    v.slide("red", 0.0).unwrap();
    v.slid(true).unwrap().unwrap();
    let now = std::fs::read_to_string(&p).unwrap();
    assert!(now.contains("mat red base=0,0.1,0.1"), "{now}");
    assert_eq!(kiln_lang::parse(&now).unwrap().materials[0].rough, 0.5);
    assert!((mean_rgb(&v.render().unwrap().rgba)[0] - dark[0]).abs() < 0.5);
    v.select("Sun").unwrap();
    v.slide("strength", 0.1).unwrap();
    v.slid(true).unwrap().unwrap();
    assert!(mean_rgb(&v.render().unwrap().rgba)[1] < dark[1] - 1.0);

    // two keys: it moves in between, and the time bar shows them
    v.undo(false).unwrap().unwrap();
    v.select("A").unwrap();
    v.key().unwrap().unwrap();
    v.set_frame(9);
    v.nudge(kiln_viewer::edit::Tool::Move, [1.0, 0.0, 0.0])
        .unwrap()
        .unwrap();
    let last = v.render().unwrap();
    v.set_frame(0);
    assert!(mad(&last.rgba, &v.render().unwrap().rgba) > 1.0);
    assert_eq!(v.over(Some(vec![])).bar, Some((0.0, vec![0.0, 1.0])));
}

/// A camera placed by its shot, and one that moves, are seen as `kiln render` draws them, also after looking around.
#[test]
fn a_shot_is_seen_as_it_is_rendered() {
    let d = dir("shot");
    let sharp = "cam C shot=portrait of=B";
    let moving = "cam C lens=35 pos=0,-5,1 rot=80,0,0\nmove C orbit of=B by=90";
    for (i, cam) in [sharp, moving].into_iter().enumerate() {
        let p = d.join(format!("t{i}.kiln"));
        let head = SCENE.split("cam C").next().unwrap();
        std::fs::write(&p, format!("{head}{cam}\n")).unwrap();
        let o = Options { width: 160, height: 90, start_frame: Some(5), ..Options::default() };
        let Some(mut v) = open(&p, &o) else { return };
        let seen = v.render().unwrap().rgba;
        v.set_viewer_cam(true);
        v.rotate(1.0, 0.3);
        assert!(mad(&v.render().unwrap().rgba, &seen) > 3.0, "{cam}: the other camera sees something else");
        v.set_viewer_cam(false);
        let again = v.render().unwrap().rgba;

        let film = film(&p);
        assert!(mad(&seen, &film) < 1.0, "{cam}: {}", mad(&seen, &film));
        assert!(mad(&again, &film) < 1.0, "{cam}, back again: {}", mad(&again, &film));

        // an edit moves the camera with its subject, without loading the scene again for a shot
        edit_file(&p, "pos=1.5,0,0.25", "pos=0.9,-0.8,0.25").unwrap();
        let r = v.reload(false).unwrap().unwrap();
        assert!(r.error.is_none() && (i == 1 || !r.reloaded), "{cam}: {r:?}");
        let (now, then) = (v.render().unwrap().rgba, self::film(&p));
        assert!(mad(&now, &seen) > 1.0, "{cam}: nothing moved");
        assert!(mad(&now, &then) < 1.5, "{cam}, edited: {}", mad(&now, &then));
    }
}

/// Each camera keeps its own picture: the viewer's while the file changes, with blur and beside a camera with two eyes; the
/// scene's after looking around. The renderer takes an edit in another way in each of these scenes.
#[test]
fn each_camera_keeps_its_own_picture() {
    let d = dir("cameras");
    let still = "cam C lens=50 pos=0,-6,1.5 rot=80,0,0";
    let goes = "cam C lens=50 pos=0,-6,1.5 rot=80,0,0\nclip go\ntrack go C.pos linear 0:0,-6,1.5 9:2,-6,2.5";
    let relief = "mat Stone { rough = 0.6; bump = noise(obj, 3)*0.05 }\nmesh rock sphere r=0.4 mat=Stone\nobj Rock mesh=rock pos=-1.5,0,0.4 disp=bump\n";
    let write = |name: &str, more: &str, cam: &str| {
        let p = d.join(format!("{name}.kiln"));
        let head = SCENE.split("cam C").next().unwrap();
        std::fs::write(&p, format!("{head}{more}{cam}\n")).unwrap();
        p
    };
    let o = Options { width: 160, height: 90, start_frame: Some(5), ..Options::default() };
    for (name, more, cam) in [
        ("plain", "", still),
        ("sky", "world strength=1 sky=true\n", still),
        ("relief", relief, goes),
        ("eyes", "", "cam C lens=50 pos=0,-6,1.5 rot=80,0,0 stereo=offaxis eyes=sbs"),
    ] {
        let p = write(name, more, cam);
        let Some(mut v) = open(&p, &o) else { return };
        let own = v.render().unwrap().rgba;
        assert!(mad(&own, &film(&p)) < 1.0, "{name}: {}", mad(&own, &film(&p)));
        v.rotate(1.0, 0.3);
        let around = v.render().unwrap().rgba;
        assert!(mad(&around, &own) > 3.0, "{name}: still the scene's camera ({})", mad(&around, &own));
        // hardly another red
        edit_file(&p, "base=0.8,0.1,0.1", "base=0.8,0.1,0.11").unwrap();
        assert!(v.reload(false).unwrap().unwrap().error.is_none());
        let edited = v.render().unwrap().rgba;
        assert!(mad(&edited, &around) < 1.5, "{name}: an edit moved the viewer camera ({})", mad(&edited, &around));
        v.set_viewer_cam(false);
        let back = v.render().unwrap().rgba;
        assert!(mad(&back, &film(&p)) < 1.0, "{name}, back again: {}", mad(&back, &film(&p)));
    }

    let p = write("blur", "render shutter=0.5\nclip go\ntrack go B.pos linear 0:1.5,0,0.25 9:-1.5,0,0.25\n", still);
    let Some(mut v) = open(&p, &o) else { return };
    v.set_mode(Mode::Pt, Some(8));
    let own = v.render().unwrap().rgba;
    v.rotate(1.0, 0.3);
    let around = v.render().unwrap().rgba;
    assert!(mad(&around, &own) > 3.0, "blurred: still the scene's camera ({})", mad(&around, &own));

    // the file moves the scene's camera: a viewer camera that nobody moved goes along, and `f` brings any other one there
    let p = write("moved", "", still);
    let Some(mut v) = open(&p, &o) else { return };
    v.render().unwrap();
    edit_file(&p, "pos=0,-6,1.5", "pos=1.5,-5,1.5").unwrap();
    let r = v.reload(false).unwrap().unwrap();
    assert!(r.error.is_none() && !r.reloaded, "{r:?}");
    let own = v.render().unwrap().rgba;
    assert!(mad(&own, &film(&p)) < 1.0);
    v.set_viewer_cam(true);
    let same = v.render().unwrap().rgba;
    assert!(mad(&same, &own) < 1.0, "the viewer camera stayed behind ({})", mad(&same, &own));
    v.rotate(1.0, 0.3);
    assert!(mad(&v.render().unwrap().rgba, &own) > 3.0);
    v.home();
    let home = v.render().unwrap().rgba;
    assert!(mad(&home, &own) < 1.0, "f went somewhere else ({})", mad(&home, &own));
}

/// Frame 5 as `kiln render` loads and draws it.
fn film(p: &Path) -> Vec<u8> {
    let s = kiln_lang::parse(&std::fs::read_to_string(p).unwrap()).unwrap();
    let mut r = kiln_render::Session::new().unwrap();
    let mut opts = kiln_render::IrOptions::default();
    opts.gltf.aspect = Some(160.0 / 90.0);
    let mut assets = kiln_render::Assets::new(p.parent().unwrap());
    r.load_ir_with(&s, &mut assets, &opts).unwrap();
    r.set_frame(5).unwrap();
    let f = r.render(&kiln_render::RenderRequest::fast(160, 90));
    f.unwrap().rgba
}
