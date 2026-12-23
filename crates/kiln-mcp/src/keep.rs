//! `rm move Hero keep=true`: the moves of a thing go, what they did stays as keys that can be edited.
//!
//! The way becomes keys of the thing, as few as hold it within a millimetre. The trunk and the arms of a figure become bone
//! keys (within a degree). Its feet become targets of their own: `ik` takes each ankle to `<Hero>.step_L`, a `con` turns the
//! foot to `<Hero>.toe_L`, so a footstep moves with the keys of these two.
//!
//! ```
//! use kiln_mcp::{keep, text::tokens};
//! assert_eq!(keep::asked(&tokens("move Hero keep=true")).unwrap().unwrap(), "Hero");
//! assert!(keep::asked(&tokens("move Hero walk")).is_none());
//! assert!(keep::asked(&tokens("move Hero walk keep=true")).unwrap().is_err());
//! ```
use crate::out::ToolError;
use crate::text::{self, Tok};
use kiln_io::glb::Assets;
use kiln_ir::{Clip, Extras, Id, Interp, Issue, ObjKind, Object, Prop, Scene, Track};
use kiln_oracle::Anim;
use kiln_rig::Rot;
use std::fmt::Write as _;
use std::path::Path;

const USAGE: &str = "rm move <thing> keep=true (all its moves become keys)";
/// Metres and degrees the keys may be off between two of them.
const PLACE: f64 = 1e-3;
const FOOT: f64 = 5e-4;
const TURN: f64 = 0.2;
const BONE: f64 = 1.0;
/// The bones that `ik` turns: where it starts from.
const LEG: f64 = 10.0;
/// The hips against their thing, m: the feet do not hang on them.
const HIPS: f64 = 4e-3;

/// The thing of `rm move <thing> keep=true`, given what follows `rm`; `None` for any other `rm`.
pub fn asked(args: &[Tok]) -> Option<Result<String, ToolError>> {
    let keep = args.iter().find_map(|t| text::kv(&t.text).filter(|k| k.0 == "keep").map(|k| k.1.to_string()))?;
    if args.first().map(|t| text::keyword(&t.text)).as_deref() != Some("move") {
        return None;
    }
    let names: Vec<String> = args[1..].iter().filter(|t| text::kv(&t.text).is_none()).map(|t| text::unquote(&t.text)).collect();
    Some(match (names.as_slice(), matches!(keep.as_str(), "true" | "on" | "yes" | "1")) {
        ([one], true) => Ok(one.clone()),
        _ => Err(ToolError::new("E_ARG", "keep=true is for all moves of one thing", USAGE)),
    })
}

/// Which of the `n` moments are needed so that what lies between is off by `tol` at most; `off(a, b, i)`: how far `i` is
/// from the straight way from `a` to `b`.
fn thin(n: usize, tol: f64, off: &dyn Fn(usize, usize, usize) -> f64) -> Vec<usize> {
    let mut keep = vec![false; n];
    let mut todo = vec![(0, n.saturating_sub(1))];
    while let Some((a, b)) = todo.pop() {
        (keep[a], keep[b]) = (true, true);
        let worst = (a + 1..b).map(|i| (off(a, b, i), i)).max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((_, i)) = worst.filter(|w| w.0 > tol) {
            todo.extend([(a, i), (i, b)]);
        }
    }
    let mut all: Vec<usize> = (0..n).filter(|i| keep[*i]).collect();
    // a moment taken early may not be needed any more once its neighbours are in
    let mut k = 1;
    while k + 1 < all.len() {
        let (a, b) = (all[k - 1], all[k + 1]);
        if (a + 1..b).all(|i| off(a, b, i) <= tol) {
            all.remove(k);
        } else {
            k += 1;
        }
    }
    // one that never changes needs one key
    if all.len() == 2 && off(0, 0, n - 1) <= 1e-3 * tol { vec![0] } else { all }
}

/// A track with the keys it needs. `scale`: 1 for metres, more for angles in radians.
fn track(target: Id, prop: Prop, times: &[f32], v: &[Vec<f64>], tol: f64) -> Track {
    let off = |a: usize, b: usize, i: usize| {
        let u = if b > a { f64::from(times[i] - times[a]) / f64::from(times[b] - times[a]) } else { 0.0 };
        (0..v[i].len()).map(|k| (v[i][k] - v[a][k] - (v[b][k] - v[a][k]) * u).powi(2)).sum::<f64>().sqrt()
    };
    let at = thin(v.len(), tol, &off);
    Track {
        target,
        prop,
        interp: Interp::Linear,
        times: at.iter().map(|i| times[*i]).collect(),
        // no digits below a hundredth of a millimetre, or of what an angle needs
        values: at.iter().flat_map(|i| v[*i].iter().map(|x| ((x * 1e5).round() / 1e5) as f32)).collect(),
    }
}

/// Puts tracks in the place of what keyed the same before.
fn put(s: &mut Scene, new: Vec<Track>) {
    for c in s.clips.iter_mut().filter(|c| c.src.is_none()) {
        c.tracks.retain(|t| !new.iter().any(|n| n.target == t.target && n.prop.group() == t.prop.group()));
    }
    let at = s.clips.iter().position(|c| c.name == "keys" && c.src.is_none()).unwrap_or_else(|| {
        let id = s.alloc_id();
        s.clips.push(Clip { id, name: "keys".into(), src: None, bind: vec![], tracks: vec![], extras: Extras::new() });
        s.clips.len() - 1
    });
    s.clips[at].tracks.extend(new);
    s.clips.retain(|c| c.src.is_some() || !c.tracks.is_empty());
}

fn list(v: &[f64]) -> String {
    let short = |v: f64| {
        let t = format!("{v:.4}");
        let t = t.trim_end_matches('0').trim_end_matches('.');
        if t == "-0" { "0" } else { t }.to_string()
    };
    v.iter().map(|v| short(*v)).collect::<Vec<_>>().join(",")
}

/// The keys of one bone, thinned out. `k`: metres in a unit of its armature.
fn bone_lines(bone: &str, keys: &[kiln_lang::rig::Key], tol: f64, k: f64) -> Vec<String> {
    let quat = |k: &kiln_lang::rig::Key| match k.rot {
        Some(Rot::Quat(q)) => Some(q.map(f64::from)),
        _ => None,
    };
    let Some(q) = keys.iter().map(quat).collect::<Option<Vec<_>>>() else { return vec![] };
    let off = |a: usize, b: usize, i: usize| {
        let u = if b > a { f64::from(keys[i].frame - keys[a].frame) / f64::from(keys[b].frame - keys[a].frame) } else { 0.0 };
        let m: [f64; 4] = std::array::from_fn(|k| q[a][k] + (q[b][k] - q[a][k]) * u);
        let l = m.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-9);
        let turn = 2.0 * (m.iter().zip(q[i]).map(|(a, b)| a * b).sum::<f64>() / l).abs().min(1.0).acos().to_degrees();
        let line = |g: &dyn Fn(usize) -> Option<[f32; 3]>| match (g(a), g(b), g(i)) {
            (Some(x), Some(y), Some(z)) => (0..3).map(|k| f64::from(z[k] - x[k]) - f64::from(y[k] - x[k]) * u).map(|d| d * d).sum::<f64>().sqrt(),
            _ => 0.0,
        };
        turn.max(line(&|i| keys[i].loc) * k / HIPS * tol).max(line(&|i| keys[i].scale) / 0.01 * tol)
    };
    let write = |i: usize| {
        let k = &keys[i];
        let mut t = format!("pose {bone} frame={}", k.frame);
        for (name, v) in [("loc", k.loc.map(|v| v.map(f64::from).to_vec())), ("quat", Some(q[i].to_vec())), ("scale", k.scale.map(|v| v.map(f64::from).to_vec()))] {
            if let Some(v) = v {
                let _ = write!(t, " {name}={}", list(&v));
            }
        }
        t
    };
    thin(keys.len(), tol, &off).into_iter().map(write).collect()
}

/// A foot that gets targets.
struct Foot {
    shin: String,
    foot: Option<String>,
    /// Names of the two empties, and where they are, frame by frame.
    names: [String; 2],
    at: [Vec<Vec<f64>>; 2],
}

/// Takes the moves of `name` out of `s` and writes what they did as keys; what to tell.
pub fn apply(s: &mut Scene, dir: &Path, name: &str) -> Result<String, ToolError> {
    let e = |m: String, h: &str| ToolError::new("E_EDIT", m, h);
    let issue = |i: Issue| ToolError::new("E_EDIT", i.msg, i.hint);
    let Some(o) = s.objects.iter().find(|o| o.name == name) else {
        return Err(e(format!("no object '{name}'"), "rm move <thing> keep=true; for a bone, name its thing: rm move Hero keep=true"));
    };
    let id = o.id;
    if o.moves.is_empty() {
        return Err(e(format!("{name} has no move lines"), "rm move <thing with move lines> keep=true"));
    }
    let camera = matches!(o.kind, ObjKind::Camera(_));
    let shutter = s.shutter();
    let mut assets = Assets::new(dir);
    let bad = |x: kiln_io::Error| ToolError::new("E_EDIT", format!("{name}: {x}"), "");
    let made: Vec<Track> = kiln_io::moves::of_scene(s, &mut assets).map_err(bad)?.into_iter().filter(|t| t.target == id).collect();
    let (low, told) = kiln_io::code::walked(s, &mut assets);
    let mine = format!("! {name} ");
    if let Some(t) = told.iter().find(|t| t.starts_with(&mine) && (t.contains("does not walk") || t.contains("does not flap") || t.contains("nothing swings"))) {
        return Err(e(t.trim_start_matches("! ").to_string(), "nothing was changed"));
    }

    // the way of the thing
    let mut tracks = vec![];
    for t in made {
        let mut t = t;
        let tol = match t.prop {
            Prop::Quat | Prop::Rot => {
                if t.prop == Prop::Quat {
                    crate::keys::quat_to_rot(&mut t);
                }
                TURN.to_radians()
            }
            Prop::Lens => 0.05,
            _ => PLACE,
        };
        let w = t.width();
        let v: Vec<Vec<f64>> = t.values.chunks(w).map(|c| c.iter().map(|v| f64::from(*v)).collect()).collect();
        if t.interp == Interp::Linear && v.len() == t.times.len() && !v.is_empty() {
            t = track(id, t.prop, &t.times, &v, tol);
        }
        tracks.push(t);
    }

    // the bones of a figure
    let mut rig = None;
    let mut feet: Vec<Foot> = vec![];
    if let Some(l) = low.object(id).filter(|l| !l.rig.is_empty() && !camera) {
        let bones = kiln_lang::rig::bone_names(&l.rig);
        let keyed = kiln_lang::rig::keys(&l.rig);
        let walks = o.moves.iter().any(|m| m.kind.legs());
        let taken = |n: &str| s.objects.iter().any(|o| o.name == n);
        let free = |n: String| if taken(&n) { (2..).map(|i| format!("{n}_{i}")).find(|n| !taken(n)).unwrap_or(n) } else { n };
        // names of rig lines have no spaces
        let base = name.split_whitespace().collect::<Vec<_>>().join("_");
        for [thigh, shin, foot] in kiln_lang::rig::legs(&bones).into_iter().filter(|_| walks) {
            let own = |b: &str| l.rig.iter().any(|x| x.starts_with(&format!("ik {b} ")));
            if own(&shin) || own(&foot) {
                continue;
            }
            let side = thigh.trim_start_matches("thigh");
            let names = [format!("{base}.step{side}"), format!("{base}.toe{side}")].map(free);
            feet.push(Foot { shin, foot: Some(foot).filter(|f| bones.contains(f)), names, at: Default::default() });
        }
        let anim = Anim::load(&low, &mut assets);
        let k = kiln_ir::math::mat4_decompose(&anim.pose(&low, low.timeline.start as f32)[&id]).2.iter().map(|v| v.abs()).sum::<f64>() / 3.0;
        let steps = !feet.is_empty();
        for f in (low.timeline.start..=low.timeline.end).filter(|_| steps) {
            let p = kiln_io::rig::pose_arm(&low, &anim.pose(&low, f as f32), l, f as f32).map_err(|x| e(x.to_string(), ""))?;
            let tail = |n: &str| p.rig.arm.find(n).map(|i| p.bone_world(i).1.map(f64::from).to_vec());
            for x in &mut feet {
                x.at[0].extend(tail(&x.shin));
                x.at[1].extend(x.foot.as_ref().and_then(|f| tail(f)));
            }
        }
        let mut lines: Vec<String> = vec![];
        let bone_of = |l: &str| l.split_whitespace().nth(1).unwrap_or("").to_string();
        for x in &l.rig {
            if !(x.starts_with("pose ") && x.contains(" frame=") && keyed.contains_key(&bone_of(x))) {
                lines.push(x.clone());
            }
        }
        for b in &bones {
            let Some(keys) = keyed.get(b) else { continue };
            let leg = feet.iter().any(|f| f.shin == *b || f.foot.as_ref() == Some(b) || f.shin.replacen("shin", "thigh", 1) == *b);
            let new = bone_lines(b, keys, if leg { LEG } else { BONE }, k.max(1e-6));
            if new.is_empty() {
                // written in another way than the moves do: as it is
                lines.extend(l.rig.iter().filter(|x| x.starts_with(&format!("pose {b} "))).cloned());
            }
            lines.extend(new);
        }
        for f in &feet {
            lines.push(format!("ik {} target={} chain=2", f.shin, f.names[0]));
            if let Some(foot) = &f.foot {
                lines.push(format!("con {foot} damped_track target={} track=y", f.names[1]));
            }
        }
        rig = Some((lines.iter().map(|l| kiln_lang::rig::canon(l)).collect::<Vec<_>>(), k.max(1e-3)));
    }
    drop(low);

    let mut tx = s.begin();
    let mut steps = vec![];
    for f in &feet {
        for (n, at) in f.names.iter().zip(&f.at).filter(|x| !x.1.is_empty()) {
            let mut t = Object::new(Id(0), n);
            t.xf.pos = std::array::from_fn(|i| at[0][i] as f32);
            steps.push((tx.add_object(t).map_err(issue)?, at));
        }
    }
    let o = tx.object(id).map_err(issue)?;
    o.moves.clear();
    if let ObjKind::Camera(c) = &mut o.kind {
        // its keys say where it is
        c.shot = None;
    }
    let mut count = 0;
    let mut scale = 1.0;
    if let Some((lines, k)) = rig {
        count = lines.iter().filter(|l| l.starts_with("pose ")).count();
        (o.rig, scale) = (lines, k);
    }
    tx.commit().map_err(|v| v.into_iter().next().map_or_else(|| e("cannot keep the moves".into(), ""), issue))?;
    let times: Vec<f32> = (s.timeline.start..=s.timeline.end).map(|f| f as f32).collect();
    tracks.extend(steps.iter().map(|(id, at)| track(*id, Prop::Pos, &times, at, FOOT * scale)));
    let keys: usize = tracks.iter().map(|t| t.times.len()).sum();
    put(s, tracks);
    if s.shutter() != shutter {
        // the blur that came with the moves stays
        s.render.shutter = shutter;
    }
    let mut out = format!("kept {name}: its moves are {keys} keys now");
    if count > 0 {
        let _ = write!(out, " and {count} pose lines");
    }
    if let Some(f) = feet.first() {
        let _ = write!(out, "; a footstep moves with the keys of {} and {} (`key {} frame=.. pos=..`)", f.names[0], f.names[1], text::quote(&f.names[0]));
    }
    Ok(out)
}
