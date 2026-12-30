//! `import "file"` in `edit`, and files `scene open=` takes besides `.kiln`: glTF, OBJ, STL, PLY, FBX, BVH, SPZ
//! ([`kiln_io::convert`]).
//!
//! `onto=<character>` takes only the motion of the file (BVH, or an FBX or glTF with an animation) and puts it on a
//! character of the scene: bones are matched by name. A character from a glTF or FBX file gets a `clip` line; a rig made
//! of `bone` lines gets bone keys.
//!
//! ```
//! use kiln_mcp::filein::parse;
//! let t = kiln_mcp::text::tokens("import \"walk.bvh\" onto=Hero scale=0.01 up=z at=1,0,0");
//! let a = parse(&t).unwrap();
//! assert_eq!((a.file.as_str(), a.onto.as_deref(), a.at, a.how.scale), ("walk.bvh", Some("Hero"), [1.0, 0.0, 0.0], Some(0.01)));
//! let e = parse(&kiln_mcp::text::tokens("import \"a.obj\" size=2")).unwrap_err();
//! assert!(e.msg.contains("size=2") && e.hint.contains("scale="));
//! ```
use crate::out::ToolError;
use crate::text::{self, Tok};
use kiln_io::convert::{self, files, How, Up};
use kiln_ir::{Id, Object, Scene};
use kiln_rig::bmath as bm;
use std::path::Path;

/// `inspect what=help sel=import`.
pub const HELP: &str = "import: `import \"model.obj\" at=x,y,z scale=N up=y|z` adds the content of a glb, gltf, obj, stl, ply, fbx, bvh, spz or dna (MetaHuman) file (a ply or spz with Gaussian splats, a photo scan, is drawn by fast and pt) (path relative to the .kiln file; scene open=<file> starts a scene from one). scale= metres per unit and up= only when the reply's size is wrong: OBJ is read as metres with Y up, STL as mm when it is longer than 10 units, PLY as metres with Z up, FBX says both itself, BVH as cm when it is taller than 5. Converted files are kept in assets/import/.
import motion: `import \"walk.bvh\" onto=Hero` moves a character that is in the scene already (Hero = its top object, its mesh or its rig empty) with the first motion of the file; bones are matched by name (Hips, LeftArm, upper_arm.L, Bip01 L Thigh, mixamorig:..), sizes and rest poses may differ. `kiln export scene.kiln -o out.obj|stl|ply|glb` writes files.
import face: `import \"Ada.dna\" face=smile,0.6` brings the meshes of a MetaHuman with that expression; face=\"0:rest 12:smile,0.6+jawOpen,0.2 40:rest\" moves it (frame:pose). Words: rest smile laugh sad angry surprised blink; or the controls of its rig (browRaiseIn, eyeBlinkL, jawOpen ..), 0 to 1 each, with + between them. bones=true brings skeleton and shape keys instead: hundreds of lines.";

const USAGE: &str = "import \"file.glb|gltf|obj|stl|ply|fbx|bvh|spz|dna\" [at=x,y,z] [scale=<metres per unit>] [up=y|z] [onto=<character>] [face=<expression>] [bones=true]";

/// One `import` statement.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub file: String,
    pub at: [f32; 3],
    pub how: How,
    pub onto: Option<String>,
}

/// Does `scene open=` import a file with this name?
pub fn opens(p: &Path) -> bool {
    convert::kind(p).is_some()
        || p.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
}

/// Parse `import "file" ...`.
pub fn parse(toks: &[Tok]) -> Result<Ask, ToolError> {
    let bad = |m: String| ToolError::new("E_ARG", m, USAGE);
    let f = toks.get(1).filter(|t| text::kv(&t.text).is_none()).ok_or_else(|| bad("import needs a file".into()))?;
    let mut a = Ask { file: text::unquote(&f.text), ..Default::default() };
    for t in &toks[2..] {
        match text::kv(&t.text) {
            Some(("at", v)) => {
                let n: Vec<f32> = v
                    .trim_matches(|c| c == '[' || c == ']')
                    .split(',')
                    .filter_map(|x| x.trim().parse().ok())
                    .collect();
                a.at = n.try_into().map_err(|_| bad(format!("at={v}: x,y,z in metres")))?;
            }
            Some(("scale", v)) => {
                let s = v.parse().ok().filter(|s: &f64| s.is_finite() && *s > 0.0);
                a.how.scale = Some(s.ok_or_else(|| bad(format!("scale={v}: metres per unit, e.g. 0.01 for centimetres")))?);
            }
            Some(("up", "y" | "Y")) => a.how.up = Some(Up::Y),
            Some(("up", "z" | "Z")) => a.how.up = Some(Up::Z),
            Some(("onto", v)) => a.onto = Some(text::unquote(v)),
            Some(("face", v)) => a.how.face = text::unquote(v),
            Some(("bones", v @ ("true" | "false"))) => a.how.bones = v == "true",
            _ => return Err(bad(format!("unknown import option '{}'", t.text))),
        }
    }
    Ok(a)
}

fn asset(e: impl ToString) -> ToolError {
    ToolError::new("E_ASSET", e.to_string(), "path is relative to the .kiln file")
}

/// The scene in the file, at its place, and what could not be kept.
pub fn read(dir: &Path, a: &Ask) -> Result<kiln_io::import::Imported, ToolError> {
    let opts = kiln_io::import::ImportOpts {
        asset_ref: a.file.clone(),
        base: Some(dir.to_path_buf()),
        ..Default::default()
    };
    let mut r = convert::import_file(&dir.join(&a.file), &opts, a.how.clone()).map_err(asset)?;
    for o in r.scene.objects.iter_mut().filter(|o| o.parent.is_none()) {
        for (p, d) in o.xf.pos.iter_mut().zip(a.at) {
            *p += d;
        }
    }
    Ok(r)
}

fn obj<'a>(s: &'a Scene, n: &str) -> Option<&'a Object> {
    s.objects.iter().find(|o| o.name == n)
}

/// The motion of the file on the character `onto`; the reply line.
pub fn motion(s: &mut Scene, dir: &Path, a: &Ask) -> Result<String, ToolError> {
    let name = a.onto.as_deref().unwrap_or_default();
    let o = obj(s, name).ok_or_else(|| {
        ToolError::new("E_REF", format!("onto={name}: no such object"), "import the character first, in its own edit")
    })?;
    let arm = o.armature.filter(|_| o.rig.is_empty()).and_then(|a| s.object(a)).unwrap_or(o);
    let (what, n, secs) = if arm.rig.iter().any(|l| l.starts_with("bone ")) {
        let id = arm.id;
        bones(s, id, dir, a)?
    } else {
        // the character's top object holds its joints; its mesh may stand next to it
        let top = root(s, joint(s, arm).unwrap_or(arm)).id;
        joints(s, top, dir, a)?
    };
    let last = (secs * s.timeline.fps).round() as i32;
    let mut l = format!("{}: {n} bones of {name} follow it, frames 0..{last} ({what})", a.file);
    if last > s.timeline.end {
        l += &format!("; the timeline ends at {}: `timeline frames={}..{last}` shows all of it", s.timeline.end, s.timeline.start);
    }
    Ok(l)
}

/// A skeleton of objects: a `clip` line that plays a file.
fn joints(s: &mut Scene, top: Id, dir: &Path, a: &Ask) -> Result<(String, usize, f32), ToolError> {
    let (rel, clip, n, secs) = convert::motion_onto(&dir.join(&a.file), s, top, dir, a.how.clone()).map_err(asset)?;
    // a file's own clip on the same joints would fight with it
    let mut assets = kiln_io::glb::Assets::new(dir);
    let ours = |id: Id| s.object(id).is_some_and(|o| root(s, joint(s, o).unwrap_or(o)).id == top);
    let old: Vec<Id> = s
        .clips
        .iter()
        .filter(|c| c.src.is_some() && c.tracks.is_empty())
        .filter(|c| {
            kiln_io::load::clip_tracks(s, c, &mut assets)
                .is_ok_and(|(t, _)| !t.is_empty() && t.iter().all(|t| ours(t.target)))
        })
        .map(|c| c.id)
        .collect();
    let gone: Vec<String> = s.clips.iter().filter(|c| old.contains(&c.id)).map(|c| c.name.clone()).collect();
    s.clips.retain(|c| !old.contains(&c.id));
    let name = (0..)
        .map(|i| if i == 0 { clip.clone() } else { format!("{clip}.{i:03}") })
        .find(|n| !s.clips.iter().any(|c| c.name == *n))
        .unwrap_or_default();
    let id = s.alloc_id();
    s.clips.push(kiln_ir::Clip {
        id,
        name: name.clone(),
        src: Some(kiln_ir::AssetRef { file: rel, frag: format!("anim:{clip}") }),
        bind: vec![],
        tracks: vec![],
        extras: Default::default(),
    });
    let mut what = format!("clip {name}");
    if !gone.is_empty() {
        what += &format!(", instead of clip {}", gone.join(", "));
    }
    Ok((what, n, secs))
}

/// A joint of the skeleton that moves the mesh of `o`.
fn joint<'a>(s: &'a Scene, o: &Object) -> Option<&'a Object> {
    let kiln_ir::ObjKind::Mesh(m) = &o.kind else { return None };
    let skin = s.skins.iter().find(|k| Some(k.id) == m.skin)?;
    s.object(*skin.joints.first()?)
}

/// What it hangs on, all the way up.
pub(crate) fn root<'a>(s: &'a Scene, mut o: &'a Object) -> &'a Object {
    while let Some(p) = o.parent.and_then(|p| s.object(p)) {
        o = p;
    }
    o
}

/// w, x, y, z (kiln-rig) from x, y, z, w (files), and back.
fn wxyz(q: [f64; 4]) -> [f64; 4] {
    [q[3], q[0], q[1], q[2]]
}
fn xyzw(q: [f32; 4]) -> [f32; 4] {
    [q[1], q[2], q[3], q[0]]
}

/// A bone, its turns and its moves.
type Track = (usize, Vec<[f64; 4]>, Vec<[f64; 3]>);

/// A rig of `bone` lines: bone keys, as few as keep the motion within half a degree.
fn bones(s: &mut Scene, arm: Id, dir: &Path, a: &Ask) -> Result<(String, usize, f32), ToolError> {
    use files::retarget::{inv, qmul, turn};
    let fps = f64::from(s.timeline.fps);
    let o = s.object(arm).ok_or_else(|| asset("no rig"))?;
    let doc = kiln_lang::rig::doc(&o.rig).map_err(|e| ToolError::new("E_RIG", e.to_string(), e.hint.clone()))?;
    let rig = kiln_rig::Armature::new(doc.bones).map_err(|e| ToolError::new("E_RIG", e.msg.clone(), e.hint.clone()))?;
    // the rig as nodes: Z up to Y up, the empty and what it hangs on, the bones at rest
    let mut t = files::Model::default();
    let mut z = files::Node::new("");
    let h = std::f32::consts::FRAC_1_SQRT_2;
    z.r = [-h, 0.0, 0.0, h];
    t.nodes.push(z);
    let mut up = vec![o];
    while let Some(p) = up[up.len() - 1].parent.and_then(|p| s.object(p)) {
        up.push(p);
    }
    for x in up.iter().rev() {
        let mut n = files::Node::new("");
        n.parent = Some(t.nodes.len() - 1);
        n.t = x.xf.pos;
        n.r = kiln_ir::math::euler_to_quat(x.xf.rot.map(f64::from)).map(|v| v as f32);
        n.s = x.xf.scale;
        t.nodes.push(n);
    }
    let first = t.nodes.len();
    for b in &rig.bones {
        let l = match b.parent {
            Some(p) => bm::mul4(&bm::inv4(&rig.bones[p].arm_mat), &b.arm_mat),
            None => b.arm_mat,
        };
        let mut n = files::Node::new(&b.def.name);
        n.parent = Some(b.parent.map_or(first - 1, |p| first + p));
        n.t = bm::loc(&l);
        n.r = xyzw(bm::m3_to_quat(&bm::normalize3(&bm::m3_of(&l))));
        t.nodes.push(n);
    }
    let (clip, n, secs) = convert::motion(&dir.join(&a.file), &t, a.how.clone(), fps).map_err(asset)?;

    // a pose is what comes on top of the rest
    let mut keys: Vec<Track> = vec![];
    for (i, k) in &clip.tracks {
        let Some(b) = i.checked_sub(first) else { continue };
        let back = inv(t.nodes[*i].r.map(f64::from));
        let at = keys.iter().position(|k| k.0 == b).unwrap_or_else(|| {
            keys.push((b, vec![], vec![]));
            keys.len() - 1
        });
        match k {
            files::Keys::Turn(v) => keys[at].1 = v.iter().map(|k| wxyz(qmul(back, k.1.map(f64::from)))).collect(),
            files::Keys::Move(v) => {
                let rest = t.nodes[*i].t;
                keys[at].2 = v.iter().map(|k| turn(back, std::array::from_fn(|c| f64::from(k.1[c] - rest[c])))).collect();
            }
            _ => {}
        }
    }
    let moved: Vec<&str> = keys.iter().map(|k| rig.bones[k.0].def.name.as_str()).collect();
    let last = (f64::from(secs) * fps).round() as i32;
    let mut out: Vec<String> = vec![];
    let mut off = vec![];
    for l in &o.rig {
        let w: Vec<&str> = l.split_whitespace().collect();
        let frame = w.iter().find_map(|x| x.strip_prefix("frame=")?.parse::<f32>().ok());
        match w[0] {
            // the keys it had there
            "pose" if moved.contains(&w[1]) && frame.is_some_and(|f| (0.0..=last as f32).contains(&f)) => {}
            "ik" if moved.contains(&w[1]) => {
                off.push(w[1].to_string());
                let l: Vec<&str> = w.iter().copied().filter(|x| !x.starts_with("influence=")).collect();
                out.push(kiln_lang::rig::canon(&format!("{} influence=0", l.join(" "))));
            }
            _ => out.push(l.clone()),
        }
    }
    let mut count = 0;
    for (b, r, p) in &keys {
        let name = &rig.bones[*b].def.name;
        let mut lines = std::collections::BTreeMap::<usize, String>::new();
        for i in few(p, 0.002, |a, b, t, v| (0..3).map(|c| (a[c] + (b[c] - a[c]) * t - v[c]).powi(2)).sum::<f64>().sqrt()) {
            *lines.entry(i).or_default() += &format!(" loc={}", nums(&p[i]));
        }
        for i in few(r, 0.5, |a, b, t, v| {
            let m: [f64; 4] = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t);
            let l = m.iter().map(|x| x * x).sum::<f64>().sqrt();
            let d = (0..4).map(|c| m[c] * v[c]).sum::<f64>().abs() / l.max(1e-9);
            2.0 * d.min(1.0).acos().to_degrees()
        }) {
            *lines.entry(i).or_default() += &format!(" quat={}", nums(&r[i]));
        }
        count += lines.len();
        out.extend(lines.into_iter().map(|(f, l)| kiln_lang::rig::canon(&format!("pose {name} frame={f}{l}"))));
    }
    if let Some(o) = s.objects.iter_mut().find(|o| o.id == arm) {
        o.rig = out;
    }
    let mut what = format!("{count} bone keys");
    if !off.is_empty() {
        what += &format!(", ik of {} is off (influence=0)", off.join(", "));
    }
    Ok((what, n, secs))
}

fn nums<const N: usize>(v: &[f64; N]) -> String {
    // `+ 0.0`: no `-0`
    v.iter().map(|x| format!("{}", (x * 1e4).round() / 1e4 + 0.0)).collect::<Vec<_>>().join(",")
}

/// The keys to keep so that `off(a, b, t, v)`, how far `v` is from the line between two of them, stays below `tol`.
fn few<T>(v: &[T], tol: f64, off: impl Fn(&T, &T, f64, &T) -> f64) -> Vec<usize> {
    let Some(last) = v.len().checked_sub(1) else { return vec![] };
    let (mut keep, mut todo) = (vec![0, last], vec![(0, last)]);
    while let Some((a, b)) = todo.pop() {
        let far = (a + 1..b)
            .map(|i| (off(&v[a], &v[b], (i - a) as f64 / (b - a) as f64, &v[i]), i))
            .max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((_, i)) = far.filter(|f| f.0 > tol) {
            keep.push(i);
            todo.extend([(a, i), (i, b)]);
        }
    }
    keep.sort_unstable();
    keep.dedup();
    // one key says it when nothing moves
    if keep.len() == 2 && off(&v[0], &v[0], 0.0, &v[last]) <= tol {
        keep.pop();
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALK: &str = "HIERARCHY
ROOT Hips
{ OFFSET 0 100 0
CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
JOINT LeftUpLeg
{ OFFSET 10 0 0
CHANNELS 3 Zrotation Xrotation Yrotation
JOINT LeftLeg
{ OFFSET 0 -50 0
CHANNELS 3 Zrotation Xrotation Yrotation
End Site
{ OFFSET 0 -50 0 } } }
JOINT RightUpLeg
{ OFFSET -10 0 0
CHANNELS 3 Zrotation Xrotation Yrotation
JOINT RightLeg
{ OFFSET 0 -50 0
CHANNELS 3 Zrotation Xrotation Yrotation
End Site
{ OFFSET 0 -50 0 } } } }
MOTION
Frames: 3
Frame Time: 0.5
0 100 0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0 100 50 0 0 0  0 -45 0  0 0 0  0 0 0  0 0 0
0 100 100 0 0 0  0 -90 0  0 0 0  0 0 0  0 0 0
";

    fn dir(n: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("kiln-filein-{n}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("walk.bvh"), WALK).unwrap();
        d
    }

    fn ask(l: &str) -> Ask {
        parse(&text::tokens(l)).unwrap()
    }

    /// Where the knee is seen from the hip at `frame`, for a rig of bones.
    fn knee(s: &Scene, rig: &str, frame: f32) -> [f32; 3] {
        let w = s.objects.iter().map(|o| (o.id, kiln_ir::math::IDENTITY)).collect();
        let p = crate::riglower::pose_arm(s, &w, obj(s, rig).unwrap(), frame).unwrap();
        let (h, t) = p.bone_world(p.rig.arm.find("thigh.L").unwrap());
        std::array::from_fn(|i| t[i] - h[i])
    }

    #[test]
    fn a_motion_moves_a_rig_of_bones() {
        let d = dir("bones");
        // hips at 1 m, a leg of 1 m, front = -y as everywhere in Kiln
        let src = "kiln 1\nscene s\ntimeline fps=24 frames=0..24\nobj Foot\nobj Rig\nbone Rig.hips head=0,0,1 tail=0,0,1.2\nbone Rig.thigh.L parent=hips head=0.1,0,1 tail=0.1,0,0.5\nbone Rig.shin.L parent=thigh.L connect head=0.1,0,0.5 tail=0.1,0,0\nbone Rig.thigh.R parent=hips head=-0.1,0,1 tail=-0.1,0,0.5\nik Rig.shin.L target=Foot chain=2\npose Rig.thigh.L frame=5 rot=0,0,30\n";
        let mut s = kiln_lang::parse(src).unwrap();
        let r = motion(&mut s, &d, &ask("import \"walk.bvh\" onto=Rig")).unwrap();
        assert!(r.contains("4 bones of Rig follow it, frames 0..24") && r.contains("ik of shin.L is off"), "{r}");
        // the left leg goes up to the front, the body walks 1 m to the front
        let k = knee(&s, "Rig", 24.0);
        assert!((k[1] + 0.5).abs() < 0.01 && k[2].abs() < 0.01, "{k:?}");
        let k = knee(&s, "Rig", 12.0);
        assert!((k[1] + 0.3535).abs() < 0.01 && (k[2] + 0.3535).abs() < 0.01, "{k:?}");
        let w = s.objects.iter().map(|o| (o.id, kiln_ir::math::IDENTITY)).collect();
        let p = crate::riglower::pose_arm(&s, &w, obj(&s, "Rig").unwrap(), 24.0).unwrap();
        let h = p.bone_world(p.rig.arm.find("hips").unwrap()).0;
        assert!((h[1] + 1.0).abs() < 0.01 && (h[2] - 1.0).abs() < 0.01, "{h:?}");
        // few lines, and they read back the same
        assert!(s.objects[1].rig.len() < 16, "{:?}", s.objects[1].rig);
        let t = kiln_lang::print(&s);
        assert_eq!(kiln_lang::print(&kiln_lang::parse(&t).unwrap()), t);
        assert!(motion(&mut s, &d, &ask("import \"walk.bvh\" onto=Nobody")).unwrap_err().msg.contains("Nobody"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_motion_moves_a_character_from_a_file() {
        let d = dir("joints");
        // the skeleton of a file, with its own motion, turned round and half as tall
        let mut s = read(&d, &ask("import \"walk.bvh\" scale=0.005 at=2,0,0")).unwrap().scene;
        let hips = s.objects.iter().find(|o| o.name.contains("Hips")).unwrap().name.clone();
        assert_eq!(s.clips.len(), 1);
        // named by its joints, and by its mesh that stands beside them
        let more = format!("mesh Box cube\nskin Sk joints={hips}\nobj Body mesh=Box skin=Sk\n");
        s = kiln_lang::parse(&(kiln_lang::print(&s) + &more)).unwrap();
        for onto in [hips.as_str(), "Body"] {
            let r = motion(&mut s, &d, &ask(&format!("import \"walk.bvh\" onto=\"{onto}\""))).unwrap();
            assert!(r.contains("5 bones") && r.contains("instead of clip"), "{r}");
            assert_eq!(s.clips.len(), 1);
        }
        let mut a = kiln_io::glb::Assets::new(&d);
        let (t, skipped) = kiln_io::load::clip_tracks(&s, &s.clips[0], &mut a).unwrap();
        assert!(skipped == 0 && t.len() >= 6, "{skipped} {}", t.len());
        let t = kiln_lang::print(&s);
        assert_eq!(kiln_lang::print(&kiln_lang::parse(&t).unwrap()), t);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn few_keys_keep_the_line() {
        let v: Vec<[f64; 1]> = (0..=20).map(|i| [if i < 10 { 0.0 } else { f64::from(i - 10) }]).collect();
        let off = |a: &[f64; 1], b: &[f64; 1], t: f64, v: &[f64; 1]| (a[0] + (b[0] - a[0]) * t - v[0]).abs();
        assert_eq!(few(&v, 1e-6, off), [0, 10, 20]);
        assert_eq!(few(&v[..5], 1e-6, off), [0]);
    }
}
