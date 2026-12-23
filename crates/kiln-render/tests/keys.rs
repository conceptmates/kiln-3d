//! No key is dropped in silence: see `every_key/mod.rs`. Needs a GPU; run it through the GPU lock.
mod every_key;
use every_key::{cases, difference, verdict};
use kiln_render::{Assets, RenderRequest, Session};

const W: u32 = 64;
const H: u32 = 36;

#[test]
fn every_key_changes_the_picture_or_is_reported() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            return kiln_skip::skip(e);
        }
    };
    let engines =
        [("preview", RenderRequest::fast(W, H)), ("fast", RenderRequest::fast_final(W, H, 8)), ("pt", RenderRequest::pt(W, H, 32))];
    let mut wrong = vec![];
    let all = cases();
    for c in &all {
        let id = s.load(&c.scene, &mut Assets::new(".")).unwrap();
        for (engine, req) in &engines {
            let [a, b] = [0, 10].map(|f| {
                s.reset_history();
                s.set_frame(f).unwrap();
                s.render(req).unwrap().rgba.iter().map(|v| f32::from(*v)).collect::<Vec<_>>()
            });
            wrong.extend(verdict(c, engine, difference(&a, &b, 4)));
        }
        s.unload(id).unwrap();
    }
    assert!(wrong.is_empty(), "{} of {} cases:\n{}", wrong.len(), all.len(), wrong.join("\n"));
}
