//! No key is dropped in silence, in EEVEE and Cycles through Blender: see kiln-render's `tests/every_key/mod.rs`.
//! `cargo test -p kiln-bridge --test keys -- --ignored`, through the GPU lock.
#[path = "../../kiln-render/tests/every_key/mod.rs"]
mod every_key;
use every_key::{cases, difference, verdict};
use kiln_bridge::session::{find_blender, BlenderSession, SessionCfg};
use std::path::Path;

#[test]
#[ignore = "needs Blender + GPU; run it alone on the graphics card"]
fn every_key_changes_the_picture_or_is_reported() {
    if find_blender(None).is_err() {
        return kiln_skip::skip("no Blender");
    }
    let work = std::env::temp_dir().join(format!("kiln-keys-{}", std::process::id()));
    let mut ss = BlenderSession::start(SessionCfg { work: work.clone(), ..SessionCfg::default() }).unwrap();
    let mut wrong = vec![];
    let all = cases();
    for c in &all {
        let l = ss.load(&c.scene, Path::new(".")).unwrap();
        if !l.warn.is_empty() {
            wrong.push(format!("{}: {:?}", c.name, l.warn));
        }
        for engine in ["eevee", "cycles"] {
            // another program may fill the card for a moment: Blender finds room again when that is over
            let mut r = ss.render(&[0, 10], engine, 16, &work.join("out"));
            for _ in 0..12 {
                if !r.as_ref().is_err_and(|e| e.to_string().contains("memory")) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(5));
                r = ss.render(&[0, 10], engine, 16, &work.join("out"));
            }
            let r = match r {
                Ok(r) => r,
                Err(e) => {
                    wrong.push(format!("{engine}: {}: {e}", c.name));
                    continue;
                }
            };
            let code = format!(
                "R = []\nfor f in (r'{}', r'{}'):\n    im = D.images.load(f); im.colorspace_settings.name = 'Non-Color'\n    R.append([round(v * 255) for v in im.pixels[:]]); D.images.remove(im)\nRESULT = R",
                r.files[0].display(),
                r.files[1].display()
            );
            let px = ss.run_bpy(&code).unwrap();
            let [a, b] = [0, 1].map(|i| {
                px["result"][i].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<_>>()
            });
            wrong.extend(verdict(c, engine, difference(&a, &b, 4)));
        }
    }
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
    assert!(wrong.is_empty(), "{} of {} cases:\n{}", wrong.len(), all.len(), wrong.join("\n"));
}
