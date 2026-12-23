//! Phase 0 `sequence.json` (a sequencer edit of whole scenes) <-> a scene whose timeline shots
//! reference other scenes (`ExtShot`).
use crate::import::Imported;
use crate::Error;
use kiln_ir::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn strip_suffix(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((base, n))
            if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) && !base.is_empty() =>
        {
            base
        }
        _ => name,
    }
}

/// Import a `sequence.json`. Strip sources `x/scene.blend` become `x/scene.kiln`; Blender's
/// `.001`-style suffixes on appended camera names are removed (the camera name inside the source scene).
///
/// ```
/// let v = serde_json::json!({"strips": [{"strip": "a", "source": "../a/scene.blend", "source_frames": [0, 9],
///     "sequence_frames": [0, 9], "scene_camera": "Camera.001"}]});
/// let r = kiln_io::sequence::import_sequence(&v, "seq").unwrap();
/// let sh = &r.scene.timeline.shots[0];
/// assert_eq!(sh.ext.as_ref().unwrap().scene, "../a/scene.kiln");
/// assert_eq!(sh.ext.as_ref().unwrap().camera, "Camera");
/// ```
pub fn import_sequence(v: &Value, name: &str) -> Result<Imported, Error> {
    let strips = v["strips"]
        .as_array()
        .ok_or_else(|| Error::Json("sequence.json: no strips".into()))?;
    let mut s = Scene::new(name);
    let mut dropped = BTreeSet::new();
    let (mut lo, mut hi) = (i32::MAX, i32::MIN);
    for st in strips {
        let fr = |k: &str| -> Result<[i32; 2], Error> {
            let a = st[k]
                .as_array()
                .filter(|a| a.len() == 2)
                .ok_or_else(|| Error::Json(format!("strip: bad {k}")))?;
            Ok([
                a[0].as_i64().unwrap_or(0) as i32,
                a[1].as_i64().unwrap_or(0) as i32,
            ])
        };
        let (src, seq) = (fr("source_frames")?, fr("sequence_frames")?);
        if src[1] - src[0] != seq[1] - seq[0] {
            dropped.insert(
                "sequence.source_frames (end: length taken from sequence_frames)".to_string(),
            );
        }
        let mut scene = st["source"].as_str().unwrap_or("").to_string();
        if let Some(b) = scene.strip_suffix(".blend") {
            scene = format!("{b}.kiln");
            dropped.insert("sequence.source (.blend -> .kiln)".to_string());
        }
        let cam = st["scene_camera"].as_str().unwrap_or("");
        if strip_suffix(cam) != cam {
            dropped.insert("sequence.scene_camera (Blender .NNN append suffix)".to_string());
        }
        let mut extras = Extras::new();
        for (k, x) in st.as_object().into_iter().flatten() {
            if !matches!(
                k.as_str(),
                "strip" | "source" | "source_frames" | "sequence_frames" | "scene_camera"
            ) {
                extras.insert(k.clone(), x.clone());
            }
        }
        let id = s.alloc_id();
        s.timeline.shots.push(Shot {
            id,
            name: st["strip"].as_str().unwrap_or("strip").to_string(),
            start: seq[0],
            end: seq[1],
            camera: None,
            ext: Some(ExtShot {
                scene,
                camera: strip_suffix(cam).to_string(),
                src: src[0],
            }),
            extras,
        });
        lo = lo.min(seq[0]);
        hi = hi.max(seq[1]);
    }
    if !strips.is_empty() {
        (s.timeline.start, s.timeline.end) = (lo, hi);
    }
    for (k, x) in v.as_object().into_iter().flatten() {
        match k.as_str() {
            "strips" => {}
            "note" | "images_missing_after_save" => {
                dropped.insert(format!("sequence.{k}"));
            }
            _ => {
                s.extras.insert(k.clone(), x.clone());
            }
        }
    }
    s.canonical_ids();
    Ok(Imported {
        scene: s,
        dropped: dropped.into_iter().collect(),
        own: true,
    })
}

/// Export the external-scene shots of a scene as `sequence.json`.
///
/// ```
/// let v = serde_json::json!({"strips": [{"strip": "a", "source": "../a/scene.blend", "source_frames": [0, 9],
///     "sequence_frames": [0, 9], "scene_camera": "Camera"}]});
/// let s = kiln_io::sequence::import_sequence(&v, "seq").unwrap().scene;
/// assert_eq!(kiln_io::sequence::export_sequence(&s)["strips"][0]["sequence_frames"], serde_json::json!([0, 9]));
/// ```
pub fn export_sequence(s: &Scene) -> Value {
    let strips: Vec<Value> = s
        .timeline
        .shots
        .iter()
        .filter_map(|sh| {
            let e = sh.ext.as_ref()?;
            let mut j = json!({"strip": sh.name, "source": e.scene, "source_frames": [e.src, e.src + sh.end - sh.start],
                               "sequence_frames": [sh.start, sh.end], "scene_camera": e.camera});
            for (k, v) in &sh.extras {
                j[k] = v.clone();
            }
            Some(j)
        })
        .collect();
    let mut v = json!({ "strips": strips });
    for (k, x) in &s.extras {
        v[k] = x.clone();
    }
    v
}
