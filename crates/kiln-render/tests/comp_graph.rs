//! A scene's `comp` graph in fast and pt: on the linear image, before exposure and the view transform, once.
use kiln_render::{Assets, Mode, RenderRequest, Session};

const SCENE: &str = "kiln 1
scene main
timeline fps=30 frames=0..1
mat floor base=0.8,0.8,0.8 rough=0.9
mat red base=0.8,0.05,0.05 rough=0.4
mat glow base=0,0,0 emit=1,0.7,0.3 emit_strength=12
mesh box cube size=1 mat=red
mesh slab cube size=1 mat=floor
mesh lamp cube size=1 mat=glow
obj Floor mesh=slab pos=0,0,-0.05 scale=4,4,0.1
obj Box mesh=box pos=0,0,0.25 scale=0.5,0.5,0.5
obj Lamp mesh=lamp pos=0.7,0.2,0.3 scale=0.12,0.12,0.5
cam Cam lens=35 pos=0,-4,1.2 rot=80,0,0
light Key area power=300 pos=-1,-1,2
";

/// One test at a time: KILN_COMP_HOST is the process's.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

fn shot(s: &mut Session, extra: &str, mode: Mode) -> Vec<u8> {
    let scene = kiln_lang::parse(&format!("{SCENE}{extra}")).expect("scene");
    s.load(&scene, &mut Assets::new(".")).expect("load");
    let req = match mode {
        Mode::Fast => RenderRequest::fast_final(320, 180, 4),
        Mode::Pt => RenderRequest::pt(320, 180, 8),
    };
    s.render(&req).expect("render").rgba
}

/// Mean and largest absolute difference in 8-bit levels.
fn diff(a: &[u8], b: &[u8]) -> (f64, u8) {
    let d = || a.iter().zip(b).map(|(x, y)| x.abs_diff(*y));
    (d().map(f64::from).sum::<f64>() / a.len() as f64, d().max().unwrap_or(0))
}

#[test]
fn graph_runs_before_exposure_and_the_view_transform() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut s) = session() else { return };
    for mode in [Mode::Fast, Mode::Pt] {
        let plain = shot(&mut s, "", mode);
        assert_eq!(s.last_comp_ms(), None);
        let node = shot(&mut s, "comp e exposure ev=1\n", mode);
        assert!(s.last_comp_ms().is_some());
        let scene = shot(&mut s, "render exposure=1\n", mode);
        assert!(diff(&plain, &node).0 > 3.0, "{mode}: the graph changed nothing");
        assert!(diff(&node, &scene).1 <= 1, "{mode}: {:?}", diff(&node, &scene));
        // two nodes that cancel out in linear light only
        let undo = shot(&mut s, "comp a math op=multiply b=0.25\ncomp b vector_math in=render op=multiply b=0.25,0.25,0.25\ncomp c vector_math op=scale scale=4\n", mode);
        assert!(diff(&undo, &plain).1 <= 1, "{mode}: {:?}", diff(&undo, &plain));
        assert_eq!(shot(&mut s, "", mode), plain, "{mode}: the graph stayed on");
    }
}

#[test]
fn bloom_line_and_graph_bloom_once() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut s) = session() else { return };
    let bloom = "bloom threshold=0.8 strength=0.6 size=0.5\n";
    for (mode, tol) in [(Mode::Fast, 0.8), (Mode::Pt, 0.05)] {
        let plain = shot(&mut s, "", mode);
        let line = shot(&mut s, bloom, mode);
        let graph = shot(&mut s, &format!("{bloom}comp e exposure ev=0\n"), mode);
        let (glow, off) = (diff(&plain, &line).0, diff(&line, &graph).0);
        assert!(glow > 1.0 && off <= tol, "{mode}: glow {glow:.2}, graph vs line {off:.3}");
    }
}

/// The card path gives the picture kiln-comp gives on the same frame through host memory, and every session has it.
#[test]
fn on_card_in_every_session() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut a) = session() else { return };
    let graph = "comp b blur size=6\ncomp g glare type=streaks quality=high threshold=0.5\ncomp l lens distort=0.2 dispersion=0.05\ncomp c curves c=0:0,0.3:0.2,1:1\n";
    let first = shot(&mut a, graph, Mode::Fast);
    assert!(a.comp_on_card());
    std::env::set_var("KILN_COMP_HOST", "1");
    let Some(mut host) = session() else { return };
    let copied = shot(&mut host, graph, Mode::Fast);
    std::env::remove_var("KILN_COMP_HOST");
    assert!(!host.comp_on_card());
    assert!(diff(&first, &copied).1 <= 1, "{:?}", diff(&first, &copied));
    // sessions on other threads at the same time, as in the MCP server
    std::thread::scope(|t| {
        for _ in 0..3 {
            t.spawn(|| {
                let Some(mut s) = session() else { return };
                for _ in 0..3 {
                    assert_eq!(shot(&mut s, graph, Mode::Fast), first);
                }
                assert!(s.comp_on_card());
            });
        }
    });
    assert_eq!(shot(&mut a, graph, Mode::Fast), first);
}

/// With motion blur the renderer makes a frame from several poses; the graph runs once, on the finished one.
#[test]
fn graph_runs_once_on_a_motion_blurred_frame() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let moving = "render shutter=0.5\nclip go\ntrack go Box.pos linear 0:-1,0,0.25 1:1,0,0.25\n";
    for host in ["0", "1"] {
        std::env::set_var("KILN_COMP_HOST", host);
        let Some(mut s) = session() else { break };
        for mode in [Mode::Fast, Mode::Pt] {
            let plain = shot(&mut s, moving, mode);
            assert!(s.last_motion().is_some_and(|m| m.poses > 1), "{mode}: no motion blur");
            let node = shot(&mut s, &format!("{moving}comp e exposure ev=1\n"), mode);
            let scene = shot(&mut s, &moving.replace("render ", "render exposure=1 "), mode);
            assert!(diff(&plain, &node).0 > 3.0, "{mode}: the graph changed nothing");
            assert!(diff(&node, &scene).1 <= 1, "{mode}: {:?}", diff(&node, &scene));
        }
        assert_eq!(shot(&mut s, "", Mode::Fast), shot(&mut s, "comp e exposure ev=0\n", Mode::Fast));
    }
    std::env::remove_var("KILN_COMP_HOST");
}

/// A flare is there while its sun is, and gone when something stands in front of the sun.
#[test]
fn a_flare_hides_with_its_sun() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut s) = session() else { return };
    // The sun is 3 degrees above the horizon, straight ahead; a high wall hides it, a low one does not.
    let sky = "light Sun sun strength=2 rot=-87,0,0\n";
    let wall = |z: f32| format!("{sky}obj Wall mesh=slab pos=0,2,{z} scale=8,0.2,{}\n", z * 2.0);
    for mode in [Mode::Fast, Mode::Pt] {
        let added = |s: &mut Session, scene: &str| {
            let plain = shot(s, scene, mode);
            diff(&plain, &shot(s, &format!("{scene}comp f flare strength=0.6\n"), mode)).0
        };
        let (free, low, hidden) = (added(&mut s, sky), added(&mut s, &wall(0.5)), added(&mut s, &wall(4.0)));
        assert!(free > 0.5 && low > 0.5, "{mode}: {free} {low}");
        assert_eq!(hidden, 0.0, "{mode}");
    }
}

/// The first frame at a new size keeps its samples, its motion blur and its graph.
#[test]
fn a_new_size_keeps_the_graph() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let moving = "render shutter=0.5\nclip go\ntrack go Box.pos linear 0:-1,0,0.25 1:1,0,0.25\n";
    for extra in ["comp e exposure ev=1\n".to_string(), format!("{moving}comp e exposure ev=1\n")] {
        let scene = kiln_lang::parse(&format!("{SCENE}{extra}")).expect("scene");
        let mut frames = vec![];
        for sizes in [&[(320, 180)][..], &[(160, 90), (320, 180)]] {
            let Some(mut s) = session() else { return };
            s.load(&scene, &mut Assets::new(".")).expect("load");
            for &(w, h) in sizes {
                let f = s.render(&RenderRequest::fast_final(w, h, 4)).expect("render");
                assert!(s.last_comp_ms().is_some(), "the graph ran at {w}x{h}");
                frames.push(f.rgba);
            }
        }
        assert!(frames[0] == frames[2], "{:?}", diff(&frames[0], &frames[2]));
    }
}
