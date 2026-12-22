//! `scene open=<file.blend>`: the scene imported through Blender (`kiln blender import`: Blender
//! exports glTF + extras, kiln-io imports them) and opened as `<file>.kiln`. The reply is a summary
//! and the drops grouped by why; the full list goes to `<file>.import.json` next to the scene.
use kiln_ir::{ObjKind, Scene};

/// Why-groups that lose nothing a render shows.
const HARMLESS: [&str; 3] = [
    "Phase 0 bookkeeping",
    "asset metadata, not scene data",
    "primitive extras have no place in the IR",
];

/// What the import brought over and what it dropped, grouped by why (largest first, at most 6
/// groups, 2 examples each). `dropped` is `(what, why)`; `ms` the whole import.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh b cube\nobj A mesh=b\nobj B mesh=b\nlight Sun sun\ncam Cam\nmat m\n").unwrap();
/// let d = vec![
///     ("extras.notes".to_string(), "Phase 0 bookkeeping".to_string()),
///     ("modifier Bevel on A".to_string(), "not representable in the IR".to_string()),
///     ("modifier Wave on B".to_string(), "not representable in the IR".to_string()),
/// ];
/// let t = kiln_mcp::blend::summary("shot.blend", &s, &d, &["card alpha on Leaf".into()], 4200.0, "shot.import.json");
/// assert_eq!(t.lines().next().unwrap(), " imported from shot.blend in 4.2 s: 4 objects (2 meshes, 1 light, 1 cam), 1 mat; converted: card alpha on Leaf");
/// assert!(t.contains("\nimport drops 3 (all: shot.import.json): 2 not representable in the IR (modifier Bevel on A, modifier Wave on B); 1 harmless"), "{t}");
/// ```
pub fn summary(
    blend: &str,
    s: &Scene,
    dropped: &[(String, String)],
    notes: &[String],
    ms: f64,
    report: &str,
) -> String {
    let count = |f: &dyn Fn(&ObjKind) -> bool| s.objects.iter().filter(|o| f(&o.kind)).count();
    let meshes = count(&|k| matches!(k, ObjKind::Mesh(_)));
    let lights = count(&|k| matches!(k, ObjKind::Light(_)));
    let cams = count(&|k| matches!(k, ObjKind::Camera(_)));
    let pl = |n: usize, w: &str| match (n, w) {
        (1, _) => format!("1 {w}"),
        (_, "mesh") => format!("{n} meshes"),
        _ => format!("{n} {w}s"),
    };
    let mut t = format!(
        " imported from {blend} in {} s: {} ({}, {}, {}), {}",
        kiln_oracle::report::num(ms / 1000.0, 1),
        pl(s.objects.len(), "object"),
        pl(meshes, "mesh"),
        pl(lights, "light"),
        pl(cams, "cam"),
        pl(s.materials.len(), "mat"),
    );
    if !notes.is_empty() {
        t += &format!("; converted: {}", notes.join(", "));
    }
    if dropped.is_empty() {
        return t + "\nimport drops nothing";
    }
    let mut groups: Vec<(&str, Vec<&str>)> = vec![];
    let mut harmless = 0;
    for (what, why) in dropped {
        if HARMLESS.contains(&why.as_str()) {
            harmless += 1;
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == why) {
            Some(g) => g.1.push(what),
            None => groups.push((why, vec![what])),
        }
    }
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    let mut parts: Vec<String> = groups
        .iter()
        .take(6)
        .map(|(why, w)| {
            let more = if w.len() > 2 { ", ..." } else { "" };
            format!(
                "{} {why} ({}{more})",
                w.len(),
                w[..w.len().min(2)].join(", ")
            )
        })
        .collect();
    if groups.len() > 6 {
        parts.push(format!("{} more groups", groups.len() - 6));
    }
    if harmless > 0 {
        parts.push(format!("{harmless} harmless"));
    }
    t + &format!(
        "\nimport drops {} (all: {report}): {}",
        dropped.len(),
        parts.join("; ")
    )
}

/// Import `blend` as `kiln` (with `.glb` / `.extras.json` next to it) and write the full report
/// to `<stem>.import.json`. Returns the summary ([`summary`]).
#[cfg(feature = "bridge")]
pub fn import(
    blend: &std::path::Path,
    kiln: &std::path::Path,
) -> Result<String, crate::backend::BackendError> {
    let t0 = std::time::Instant::now();
    let r =
        kiln_bridge::export::import_blend(blend, kiln, None, None).map_err(crate::bridge::conv)?;
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    let dropped: Vec<(String, String)> = r
        .dropped
        .iter()
        .map(|d| (d.what.clone(), d.why.clone()))
        .collect();
    let stem = kiln
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "scene".into());
    let report = kiln.with_file_name(format!("{stem}.import.json"));
    let json = serde_json::json!({
        "blend": blend.display().to_string(),
        "kiln": r.kiln.display().to_string(),
        "glb": r.glb.display().to_string(),
        "extras": r.extras.display().to_string(),
        "notes": r.notes,
        "dropped": r.dropped.iter().map(|d| serde_json::json!({"what": d.what, "why": d.why})).collect::<Vec<_>>(),
        "ms": {"blender": r.blender_ms.round(), "gltf_export": r.export_ms.round(), "import": (r.import_ms * 10.0).round() / 10.0},
    });
    // the report is a convenience: a failed write still leaves the imported scene
    let _ = std::fs::write(
        &report,
        serde_json::to_string_pretty(&json).unwrap_or_default(),
    );
    let name = |p: &std::path::Path| {
        p.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    Ok(summary(
        &name(blend),
        &r.scene,
        &dropped,
        &r.notes,
        ms,
        &name(&report),
    ))
}
