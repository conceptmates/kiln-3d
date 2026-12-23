//! Metarigs in `edit` (kiln-parts [`kiln_parts::rigs`]): after `add part=biped_rig` and moving its
//! landmark empties onto the mesh,
//!
//! * `fit <Rig>`: the landmarks become `bone` / `ik` lines on the rig empty
//!   ([`kiln_parts::rigs::fit`]) and the landmark empties go (bone names would clash with them);
//! * `bind <Mesh> [<Mesh>..] rig=<Rig>`: Blender's automatic weights (bone heat,
//!   [`kiln_parts::rigs::bind`]) skin each mesh object to the rig's bones. The weighted mesh goes to
//!   `assets/rigs/<obj>-<hash>.glb` (JOINTS_0 / WEIGHTS_0, at most 4 bones per vertex as glTF
//!   allows), its joint names to the mesh's `kiln_joints` extra, and the object gets
//!   `armature=<Rig>`. Native renders and the bridge then deform it like any skinned mesh.
//!
//! ```
//! use kiln_mcp::rigbind::{parse, Op};
//! let t = kiln_mcp::text::tokens("Body Arm.L rig=Rig");
//! assert!(matches!(parse("bind", &t), Some(Ok(Op::Bind(o, r))) if o == ["Body", "Arm.L"] && r == "Rig"));
//! assert!(matches!(parse("fit", &kiln_mcp::text::tokens("Rig")), Some(Ok(Op::Fit(r))) if r == "Rig"));
//! assert!(parse("fit", &kiln_mcp::text::tokens("")).unwrap().is_err());
//! assert!(parse("obj", &t).is_none());
//! ```
use crate::out::ToolError;
use crate::parts::tool_error;
use crate::text::{self, Tok};
use kiln_ir::{AssetRef, Id, Issue, Mesh, MeshInst, MeshSrc, ObjKind, Object, Scene};
use std::path::Path;

/// One `fit` / `bind` statement.
#[derive(Clone, Debug)]
pub enum Op {
    Fit(String),
    Bind(Vec<String>, String),
    /// `rm move Hero keep=true` ([`crate::keep`]).
    Keep(String),
    /// `import "walk.bvh" onto=Rig` ([`crate::filein`]).
    Motion(crate::filein::Ask),
}

fn usage(kw: &str) -> &'static str {
    if kw == "fit" {
        "fit <Rig> (after add part=biped_rig and moving its landmark empties onto the mesh)"
    } else {
        "bind <Mesh> [<Mesh>..] rig=<Rig> (after fit <Rig>)"
    }
}

/// Parse a `fit` / `bind` statement (`kw` lower-case, `args` after it); `None` for other keywords.
pub fn parse(kw: &str, args: &[Tok]) -> Option<Result<Op, ToolError>> {
    if !matches!(kw, "fit" | "bind") {
        return None;
    }
    let mut names = vec![];
    let mut rig = None;
    for t in args {
        match text::kv(&t.text) {
            Some(("rig", v)) => rig = Some(text::unquote(v)),
            Some((k, _)) => {
                return Some(Err(ToolError::new(
                    "E_ARG",
                    format!("{kw} has no key '{k}'"),
                    usage(kw),
                )))
            }
            None => names.push(text::unquote(&t.text)),
        }
    }
    Some(match (kw, names.len(), rig) {
        ("fit", 1, None) => Ok(Op::Fit(names.remove(0))),
        ("bind", n, Some(r)) if n > 0 => Ok(Op::Bind(names, r)),
        _ => Err(ToolError::new("E_ARG", format!("bad {kw} line"), usage(kw))),
    })
}

fn issue(i: Issue) -> ToolError {
    ToolError::new("E_EDIT", i.msg, i.hint)
}

fn issues(v: Vec<Issue>) -> ToolError {
    v.into_iter()
        .next()
        .map(issue)
        .unwrap_or_else(|| ToolError::new("E_EDIT", "rig edit failed", ""))
}

/// Run `op` on `s` (inside an edit, after its parts were added); returns its reply lines.
pub fn apply(s: &mut Scene, dir: &Path, op: &Op) -> Result<String, ToolError> {
    match op {
        Op::Fit(r) => fit(s, r),
        Op::Keep(n) => crate::keep::apply(s, dir, n),
        Op::Motion(a) => crate::filein::motion(s, dir, a),
        Op::Bind(objs, r) => {
            let mut out = vec![];
            for o in objs {
                out.push(bind(s, dir, o, r)?);
            }
            Ok(out.join("\n"))
        }
    }
}

fn fit(s: &mut Scene, rig: &str) -> Result<String, ToolError> {
    let r = kiln_parts::rigs::scene_rig(s, rig).map_err(tool_error)?;
    let bones =
        kiln_parts::rigs::fit(r.template, &r.landmarks, r.with_optional).map_err(tool_error)?;
    let lines: Vec<String> = kiln_parts::rigs::rig_lines(rig, r.template, &bones)
        .lines()
        .map(kiln_lang::rig::canon)
        .collect();
    let rid = s
        .objects
        .iter()
        .find(|o| o.name == rig)
        .map(|o| o.id)
        .ok_or_else(|| ToolError::new("E_EDIT", format!("no object '{rig}'"), ""))?;
    let lms: Vec<&str> = r
        .template
        .landmarks(r.with_optional)
        .iter()
        .map(|l| l.0)
        .collect();
    let gone: Vec<Id> = s
        .objects
        .iter()
        .filter(|o| {
            o.parent == Some(rid)
                && o.name
                    .strip_prefix(rig)
                    .and_then(|n| n.strip_prefix('.'))
                    .is_some_and(|n| lms.contains(&n))
        })
        .map(|o| o.id)
        .collect();
    let mut tx = s.begin();
    for id in &gone {
        tx.remove(*id).map_err(issue)?;
    }
    let o = tx.object(rid).map_err(issue)?;
    let kept: Vec<String> = o
        .rig
        .iter()
        .filter(|l| !matches!(l.split_whitespace().next(), Some("bone" | "ik")))
        .cloned()
        .collect();
    o.rig = lines;
    o.rig.extend(kept);
    tx.commit().map_err(issues)?;
    let ik = r.template.iks.len();
    Ok(format!(
        "fit {rig}: {} bones{} from {} landmarks (the landmark empties are gone; `bone {rig}.<bone> head= tail=` adjusts one); next: bind <Mesh> rig={rig}",
        bones.len(),
        if ik > 0 { format!(", {ik} ik") } else { String::new() },
        gone.len()
    ))
}

/// FNV-1a, for the bound mesh's file name.
fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, x| {
        (h ^ *x as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

fn bind(s: &mut Scene, dir: &Path, obj: &str, rig: &str) -> Result<String, ToolError> {
    let t0 = std::time::Instant::now();
    let e = |m: String, h: String| ToolError::new("E_EDIT", m, h);
    let ro = s.objects.iter().find(|o| o.name == rig).ok_or_else(|| {
        e(
            format!("no object '{rig}'"),
            "rig=<the armature empty, e.g. the biped_rig part>".into(),
        )
    })?;
    if !ro.rig.iter().any(|l| l.starts_with("bone ")) {
        return Err(e(
            format!("'{rig}' has no bones"),
            format!("fit {rig} first (or add `bone {rig}.<name> head= tail=` lines)"),
        ));
    }
    let rid = ro.id;
    let doc = kiln_lang::rig::doc(&ro.rig).map_err(|x| e(format!("{rig}: {x}"), String::new()))?;
    let names: Vec<&str> = s.objects.iter().map(|o| o.name.as_str()).collect();
    let (built, _) = doc
        .build(&names)
        .map_err(|x| e(format!("{rig}: {x}"), String::new()))?;
    let defs: Vec<kiln_rig::BoneDef> = built.arm.bones.iter().map(|b| b.def.clone()).collect();
    let worlds = s.world_matrices();
    let aw = crate::riglower::to_rig(&worlds[&rid]);
    let m = kiln_parts::rigs::scene_mesh(s, dir, obj).map_err(tool_error)?;
    let (arm, w) = kiln_parts::rigs::bind(&defs, &aw, &m.verts, &m.polys).map_err(tool_error)?;
    let joints: Vec<String> = arm.bones.iter().map(|b| b.def.name.clone()).collect();
    let o = s
        .objects
        .iter()
        .find(|o| o.name == obj)
        .ok_or_else(|| e(format!("no object '{obj}'"), String::new()))?;
    let oid = o.id;
    let ObjKind::Mesh(mi) = &o.kind else {
        return Err(e(format!("'{obj}' is not a mesh object"), String::new()));
    };
    let mesh = s
        .meshes
        .iter()
        .find(|x| x.id == mi.mesh)
        .cloned()
        .ok_or_else(|| e(format!("'{obj}': mesh missing"), String::new()))?;
    let mut data = match &mesh.src {
        MeshSrc::Ref(r) => kiln_io::load::mesh_data(&mut kiln_io::glb::Assets::new(dir), r)
            .map_err(|x| ToolError::new("E_IO", format!("{}: {x}", r.file), ""))?,
        MeshSrc::Inline(d) => (**d).clone(),
        MeshSrc::Prim(p) => kiln_io::prim::build(p),
    };
    // weights per welded vertex onto every original vertex: the 4 strongest, normalised
    let mut maps = m.remap.iter();
    let (mut unweighted, mut used) = (0usize, vec![false; joints.len()]);
    for p in &mut data.prims {
        let n = p.positions.len();
        p.joints = vec![[0; 4]; n];
        p.weights = vec![[0.0; 4]; n];
        if p.mode != 4 {
            continue;
        }
        let Some(map) = maps.next() else { break };
        for (v, &wi) in map.iter().enumerate() {
            let mut ws = w[wi as usize].clone();
            ws.sort_by(|a, b| b.1.total_cmp(&a.1));
            ws.truncate(4);
            let sum: f32 = ws.iter().map(|x| x.1).sum();
            if sum <= 0.0 {
                unweighted += 1;
                continue;
            }
            for (k, (b, x)) in ws.iter().enumerate() {
                p.joints[v][k] = *b as u16;
                p.weights[v][k] = x / sum;
                used[*b as usize] = true;
            }
        }
    }
    // the weighted mesh as a GLB of its own
    let mut tmp = Scene::new("bound");
    let mut tx = tmp.begin();
    let mid = tx
        .add_mesh(Mesh {
            id: Id(0),
            name: "m".into(),
            src: MeshSrc::Inline(Box::new(data)),
            mats: vec![],
            targets: vec![],
            extras: Default::default(),
        })
        .map_err(issue)?;
    let mut to = Object::new(Id(0), "m");
    to.kind = ObjKind::Mesh(MeshInst {
        mesh: mid,
        skin: None,
        morph: vec![],
        outline: None,
    });
    tx.add_object(to).map_err(issue)?;
    tx.commit().map_err(issues)?;
    let ex = kiln_io::export::export(&tmp, &mut kiln_io::glb::Assets::new(dir))
        .map_err(|x| ToolError::new("E_IO", format!("bind {obj}: {x}"), ""))?;
    let stem: String = obj
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let rel = format!("assets/rigs/{stem}-{:016x}.glb", fnv(&ex.glb));
    let path = dir.join(&rel);
    let io = |x: std::io::Error| ToolError::new("E_IO", format!("{}: {x}", path.display()), "");
    std::fs::create_dir_all(path.parent().unwrap_or(dir)).map_err(io)?;
    std::fs::write(&path, &ex.glb).map_err(io)?;
    // a new mesh for this object (the old one may be shared); a previous binding's mesh goes
    let shared = s
        .objects
        .iter()
        .any(|x| x.id != oid && matches!(&x.kind, ObjKind::Mesh(i) if i.mesh == mesh.id));
    let rebound = !shared && mesh.extras.contains_key("kiln_joints");
    let mut name = format!("{obj}_skin");
    let mut k = 2;
    while s.meshes.iter().any(|x| x.name == name) {
        name = format!("{obj}_skin{k}");
        k += 1;
    }
    let mut extras = mesh.extras.clone();
    extras.insert("kiln_joints".into(), serde_json::json!(joints));
    let mut tx = s.begin();
    let nid = tx
        .add_mesh(Mesh {
            id: Id(0),
            name,
            src: MeshSrc::Ref(AssetRef {
                file: rel.clone(),
                frag: "mesh:@0".into(),
            }),
            mats: mesh.mats.clone(),
            targets: mesh.targets.clone(),
            extras,
        })
        .map_err(issue)?;
    let o = tx.object(oid).map_err(issue)?;
    if let ObjKind::Mesh(i) = &mut o.kind {
        i.mesh = nid;
        i.skin = None;
    }
    o.armature = Some(rid);
    if rebound {
        tx.remove(mesh.id).map_err(issue)?;
    }
    tx.commit().map_err(issues)?;
    Ok(format!(
        "bind {obj} rig={rig}: {} verts on {} of {} bones{}, {:.0} ms -> {rel}",
        m.verts.len(),
        used.iter().filter(|u| **u).count(),
        joints.len(),
        if unweighted > 0 {
            format!(" ({unweighted} vertex copies no bone reaches stay put)")
        } else {
            String::new()
        },
        t0.elapsed().as_secs_f64() * 1e3
    ))
}
