//! The motion line's child spin against its parent, and the inline sheet of a video's stills.
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::Path;

fn server(name: &str) -> (std::path::PathBuf, Server) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ms-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    let (t, e) = s.call("edit", &json!({"kiln": "mesh b cube size=0.4\nobj Arm mesh=b pos=0,0,1\nobj Wheel mesh=b pos=1,0,0 parent=Arm\nobj Tag mesh=b pos=0,1,0 parent=Arm\nkey Arm frame=0 rot=0,0,0\nkey Arm frame=59 rot=0,0,90\nkey Wheel frame=0 rot=0,0,0\nkey Wheel frame=59 rot=0,0,120"}));
    assert!(!e, "{t}");
    (d, s)
}

#[test]
fn child_spin_is_told_apart_from_its_parents() {
    let (_, mut s) = server("spin");
    let (t, e) = s.call("inspect", &json!({"what": "anim"}));
    assert!(!e, "{t}");
    assert!(t.contains("Wheel swings 120° on top of Arm's turn"), "{t}");
    assert!(
        t.contains("Arm swings 90°") && !t.contains("Arm swings 90° on top"),
        "{t}"
    );
}

#[test]
fn inline_video_shows_its_stills_as_one_sheet() {
    let (d, mut s) = server("stills");
    let size = |s: &mut Server| {
        let v = s.take_images();
        assert_eq!(v.len(), 1);
        let i = image::load_from_memory(&v[0]).unwrap();
        (i.width(), i.height())
    };
    let go = |s: &mut Server, st: &str| {
        let (t, e) = s.call("render", &json!({"mode": "pt", "frames": "0..5", "res": "320x180", "out": "o.mp4", "stills": st, "inline": true, "wait": true}));
        assert!(!e, "{t}");
    };
    go(&mut s, "2");
    let one = size(&mut s);
    go(&mut s, "0,2,5");
    let many = size(&mut s);
    assert!(many.0 * many.1 > one.0 * one.1, "{one:?} {many:?}");
    assert!(d.join("frames/frame_0005.png").is_file());
}
