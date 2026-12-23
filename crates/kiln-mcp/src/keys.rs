//! `key <obj> frame=N pos=x,y,z rot=rx,ry,rz scale=s vis=on|off [interp=linear|step|cubic]
//! [clear=true]`: keyframes as an edit line (agent test v3 sent `key ...` and probed for it).
//!
//! A key goes into the object's inline track for that channel. A channel a file clip keys is
//! copied first, so the key lands in the existing curve as in Blender, and the inline track then
//! replaces the file channel (`kiln_io::load::clip_tracks`). `clear=true` starts the channel
//! empty. Lens, power, color, focus and fstop key cameras and lights the same way.

use crate::out::ToolError;
use crate::text::{self, Tok};
use kiln_ir::math::quat_to_euler;
use kiln_ir::{Clip, Extras, Interp, Kind, LightKind, ObjKind, Prop, Scene, Track};
use kiln_oracle::Anim;

const HINT: &str = "key <obj> frame=N pos=x,y,z rot=rx,ry,rz scale=s vis=on|off interp=linear|step|cubic clear=true";

/// One parsed `key` line.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyLine {
    pub obj: String,
    pub frame: f32,
    /// Values in IR units (rot in radians).
    pub vals: Vec<(Prop, Vec<f32>)>,
    pub interp: Option<Interp>,
    pub clear: bool,
    /// The power is `strength=`: W/m2 for a sun.
    pub strength: bool,
}

/// Numbers; angles come in degrees or as `1.57rad`, a colour also as `#ff8000`: as on every other line.
fn nums(v: &str, p: Prop) -> Option<Vec<f32>> {
    if p == Prop::Color {
        if let Some(c) = crate::words::colour(v) {
            return kiln_lang::num::hex_to_linear(&c).map(|c| c[..3].to_vec());
        }
    }
    let angle = p == Prop::Rot || p.is_angle();
    let one = |x: &str| match x.strip_suffix("rad").filter(|_| angle) {
        Some(r) => r.parse::<f32>().ok().map(f32::to_degrees),
        None => x.parse::<f32>().ok(),
    };
    v.split(',').map(|x| one(x.trim())).collect()
}

/// Parse the words after `key`.
///
/// ```
/// let t = kiln_mcp::text::tokens("key Box frame=30 rot=0,0,90 scale=2 vis=off interp=step");
/// let k = kiln_mcp::keys::parse(&t[1..]).unwrap();
/// assert_eq!((k.obj.as_str(), k.frame, k.vals.len()), ("Box", 30.0, 3));
/// assert!((k.vals[0].1[2] - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
/// assert_eq!(k.vals[1].1, vec![2.0, 2.0, 2.0]);
/// assert_eq!(k.vals[2], (kiln_ir::Prop::Vis, vec![0.0]));
/// assert!(kiln_mcp::keys::parse(&kiln_mcp::text::tokens("key Box rot=1,2,3")).is_err());
/// let v = |l: &str| kiln_mcp::keys::parse(&kiln_mcp::text::tokens(l)[1..]).unwrap().vals[0].1.clone();
/// assert!((v("key Box frame=1 rot=0,0,1.5rad")[2] - 1.5).abs() < 1e-6);
/// assert_eq!(v("key Sun frame=1 color=#ff0000"), [1.0, 0.0, 0.0]);
/// ```
pub fn parse(toks: &[Tok]) -> Result<KeyLine, ToolError> {
    let err = |msg: String, col: usize| ToolError::new("E_PARSE", msg, HINT).at(1, col);
    let mut k = KeyLine {
        obj: String::new(),
        frame: f32::NAN,
        vals: vec![],
        interp: None,
        clear: false,
        strength: false,
    };
    for t in toks {
        let Some((key, v)) = text::kv(&t.text) else {
            if k.obj.is_empty() {
                k.obj = text::unquote(&t.text);
                continue;
            }
            return Err(err(format!("unexpected '{}'", t.text), t.col));
        };
        let key = key.to_lowercase();
        let bad = || err(format!("bad value {key}={v}"), t.col);
        let on = |v: &str| {
            matches!(
                v.to_lowercase().as_str(),
                "on" | "true" | "yes" | "1" | "show"
            )
        };
        let (prop, w) = match key.as_str() {
            "frame" | "f" | "at" | "time" => {
                k.frame = v.parse().map_err(|_| bad())?;
                continue;
            }
            "interp" | "interpolation" => {
                k.interp = Some(match v.to_lowercase().as_str() {
                    "step" | "constant" => Interp::Step,
                    "linear" => Interp::Linear,
                    "cubic" | "bezier" | "smooth" | "ease" => Interp::Cubic,
                    _ => return Err(bad()),
                });
                continue;
            }
            "clear" | "reset" | "new" => {
                k.clear = on(v);
                continue;
            }
            "pos" | "location" | "loc" => (Prop::Pos, 3),
            "rot" | "rotation" => (Prop::Rot, 3),
            "scale" => (Prop::Scale, 3),
            "vis" | "visible" | "show" | "hide" => {
                let shown = on(v) != (key == "hide");
                k.vals.push((Prop::Vis, vec![if shown { 1.0 } else { 0.0 }]));
                continue;
            }
            "lens" => (Prop::Lens, 1),
            "power" | "energy" => (Prop::Power, 1),
            "strength" => {
                k.strength = true;
                (Prop::Power, 1)
            }
            "radius" => (Prop::Radius, 1),
            "angle" => (Prop::Angle, 1),
            "cone" => (Prop::Cone, 1),
            "size" => (Prop::Size, 2),
            "color" | "colour" => (Prop::Color, 3),
            "focus" => (Prop::Focus, 1),
            "fstop" => (Prop::Fstop, 1),
            _ => {
                let mut e = err(format!("unknown key '{key}' for key"), t.col);
                e.hint = "valid: frame pos rot scale vis interp clear lens focus fstop power strength color radius angle cone size".into();
                return Err(e);
            }
        };
        let mut x = nums(v, prop).ok_or_else(bad)?;
        if matches!(prop, Prop::Scale | Prop::Size) && x.len() == 1 {
            x = vec![x[0]; w];
        }
        if x.len() != w {
            return Err(err(
                format!("{key} needs {w} numbers, got {}", x.len()),
                t.col,
            ));
        }
        if prop == Prop::Rot || prop.is_angle() {
            x.iter_mut().for_each(|a| *a = a.to_radians());
        }
        k.vals.push((prop, x));
    }
    if k.obj.is_empty() {
        return Err(err("key needs an object".into(), 1));
    }
    if k.frame.is_nan() {
        return Err(err(format!("key {} needs frame=N", k.obj), 1));
    }
    if k.vals.is_empty() {
        return Err(err(format!("key {} sets nothing", k.obj), 1));
    }
    Ok(k)
}

/// Values per key of `t` (x3 for cubic).
fn per(t: &Track) -> usize {
    t.width() * if t.interp == Interp::Cubic { 3 } else { 1 }
}

/// Drop cubic tangents (keep the values) so a key can be set without them.
fn uncubic(t: &mut Track) {
    if t.interp != Interp::Cubic {
        return;
    }
    let w = t.width();
    t.values = t
        .values
        .chunks(3 * w)
        .flat_map(|c| c[w..2 * w].to_vec())
        .collect();
    t.interp = Interp::Linear;
}

/// Quaternion keys -> Euler keys, unwrapped key to key (so a spin keeps its turns).
pub(crate) fn quat_to_rot(t: &mut Track) {
    uncubic(t);
    let mut prev: Option<[f64; 3]> = None;
    let mut out = vec![];
    for q in t.values.chunks(4) {
        let mut e = quat_to_euler([q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64]);
        if let Some(p) = prev {
            for i in 0..3 {
                let d = (e[i] - p[i] + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI;
                e[i] = p[i] + d;
            }
        }
        prev = Some(e);
        out.extend(e.iter().map(|x| *x as f32));
    }
    t.values = out;
    t.prop = Prop::Rot;
}

/// Insert or replace the key at `frame`.
fn set_key(t: &mut Track, frame: f32, v: &[f32]) {
    let n = per(t);
    let full: Vec<f32> = if t.interp == Interp::Cubic {
        let z = vec![0.0; v.len()];
        [z.clone(), v.to_vec(), z].concat()
    } else {
        v.to_vec()
    };
    match t.times.iter().position(|x| (*x - frame).abs() < 1e-3) {
        Some(i) => t.values.splice(i * n..(i + 1) * n, full).for_each(drop),
        None => {
            let i = t
                .times
                .iter()
                .position(|x| *x > frame)
                .unwrap_or(t.times.len());
            t.times.insert(i, frame);
            t.values.splice(i * n..i * n, full).for_each(drop);
        }
    }
}

/// Apply one `key` line to `s`; `anim` is `s`'s merged animation (file clips included). Returns
/// what changed, e.g. `key Box.rot f30 (from clip spin)`.
///
/// ```
/// use kiln_mcp::{keys, text::tokens};
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube\nobj Box mesh=m\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// for l in ["key Box frame=0 rot=0,0,0", "key Box frame=30 rot=0,0,-360"] {
///     keys::apply(&mut s, &a, &keys::parse(&tokens(l)[1..]).unwrap()).unwrap();
/// }
/// let t = &s.clips[0].tracks[0];
/// assert_eq!((s.clips[0].name.as_str(), t.prop, t.times.clone()), ("keys", kiln_ir::Prop::Rot, vec![0.0, 30.0]));
/// assert!(kiln_lang::print(&s).contains("track keys Box.rot linear 0:0,0,0 30:0,0,-360"));
/// ```
pub fn apply(s: &mut Scene, anim: &Anim, k: &KeyLine) -> Result<String, ToolError> {
    let Some(id) = s.index().find(Kind::Object, &k.obj) else {
        return Err(ToolError::new(
            "E_EDIT",
            format!("key: no object '{}'", k.obj),
            "key <existing obj> frame=N ...",
        ));
    };
    let sun = s.object(id).is_some_and(|o| matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun));
    let mut done = vec![];
    for (prop, v) in &k.vals {
        let lux = (*prop == Prop::Power && k.strength && sun).then(|| vec![v[0] * 683.0]);
        let v = lux.as_ref().unwrap_or(v);
        let g = prop.group();
        // the inline track of this channel, else a copy of the file clip's
        let at = s.clips.iter().enumerate().find_map(|(ci, c)| {
            c.tracks
                .iter()
                .position(|t| t.target == id && t.prop.group() == g)
                .map(|ti| (ci, ti))
        });
        let mut from = false;
        let (ci, ti) = match at {
            Some(x) => x,
            None => {
                let file = anim
                    .tracks
                    .get(&id)
                    .and_then(|ts| ts.iter().find(|t| t.prop.group() == g))
                    .cloned();
                from = file.is_some() && !k.clear;
                let mut t = file.unwrap_or(Track {
                    target: id,
                    prop: *prop,
                    interp: Interp::Linear,
                    times: vec![],
                    values: vec![],
                });
                t.target = id;
                let ci = match s
                    .clips
                    .iter()
                    .position(|c| c.name == "keys" && c.src.is_none())
                {
                    Some(ci) => ci,
                    None => {
                        let cid = s.alloc_id();
                        s.clips.push(Clip {
                            id: cid,
                            name: "keys".into(),
                            src: None,
                            bind: vec![],
                            tracks: vec![],
                            extras: Extras::new(),
                        });
                        s.clips.len() - 1
                    }
                };
                s.clips[ci].tracks.push(t);
                (ci, s.clips[ci].tracks.len() - 1)
            }
        };
        let t = &mut s.clips[ci].tracks[ti];
        if k.clear {
            t.times.clear();
            t.values.clear();
            t.prop = *prop;
        }
        // a file clip's quaternion channel becomes Euler keys, so later keys can turn past 180°
        if t.prop == Prop::Quat && *prop == Prop::Rot {
            quat_to_rot(t);
        }
        if let Some(i) = k.interp {
            if i != Interp::Cubic {
                uncubic(t);
            } else if t.interp != Interp::Cubic {
                let w = t.width();
                t.values = t
                    .values
                    .chunks(w)
                    .flat_map(|c| [vec![0.0; w], c.to_vec(), vec![0.0; w]].concat())
                    .collect();
            }
            t.interp = i;
        }
        if t.prop == Prop::Vis {
            uncubic(t);
            t.interp = Interp::Step;
        }
        set_key(t, k.frame, v);
        let what = format!("key {}.{} f{}", k.obj, t.prop.key(), k.frame);
        done.push(if from {
            format!("{what} (clip keys copied, now inline)")
        } else {
            what
        });
    }
    Ok(done.join(", "))
}

/// `obj X rot+=a,b,c` / `pos+=` on a keyed object: the same offset on every key of that channel
/// (degrees for rot), as Blender's Graph Editor moves a whole curve; else the keys override the
/// new static value (K8 toon r1 parented the keyed Figure under a new empty to turn it).
/// `false` when nothing keys the channel.
///
/// ```
/// use kiln_mcp::{keys, text::tokens};
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube\nobj F mesh=m\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// for l in ["key F frame=0 rot=0,0,-20", "key F frame=10 rot=0,0,30"] {
///     keys::apply(&mut s, &a, &keys::parse(&tokens(l)[1..]).unwrap()).unwrap();
/// }
/// assert!(keys::offset(&mut s, &a, "F", kiln_ir::Prop::Rot, [0.0, 0.0, -90.0]));
/// let p = kiln_lang::print(&s);
/// assert!(p.contains("F.rot linear 0:0,0,-110") && p.contains(" 10:0,0,-60"), "{p}");
/// ```
pub fn offset(s: &mut Scene, anim: &Anim, name: &str, g: Prop, d: [f32; 3]) -> bool {
    let Some(id) = s.objects.iter().find(|o| o.name == name).map(|o| o.id) else {
        return false;
    };
    let Some((ci, ti)) = channel(s, anim, id, g) else {
        return false;
    };
    let t = &mut s.clips[ci].tracks[ti];
    if t.prop == Prop::Quat {
        quat_to_rot(t);
    }
    let w = t.width();
    if w != 3 {
        return false;
    }
    let d = if g == Prop::Rot {
        d.map(f32::to_radians)
    } else {
        d
    };
    let (per, off) = if t.interp == Interp::Cubic {
        (3 * w, w)
    } else {
        (w, 0)
    };
    for i in 0..t.times.len() {
        for (c, x) in d.iter().enumerate() {
            t.values[i * per + off + c] += x;
        }
    }
    true
}

/// One parsed `amp` line: `amp <objects> x=F [pos=true]`.
#[derive(Clone, Debug, PartialEq)]
pub struct AmpLine {
    /// Object selector (name or glob, e.g. `upper_arm*`).
    pub sel: String,
    pub x: f32,
    pub pos: bool,
}

const AMP_HINT: &str =
    "amp <objects> x=1.5 [pos=true] (x=-1 mirrors a swing to the other side of its rest rot=)";

/// Parse the words after `amp`.
///
/// ```
/// let t = kiln_mcp::text::tokens("amp upper_arm* x=2.5 pos=true");
/// let a = kiln_mcp::keys::parse_amp(&t[1..]).unwrap();
/// assert_eq!((a.sel.as_str(), a.x, a.pos), ("upper_arm*", 2.5, true));
/// assert!(kiln_mcp::keys::parse_amp(&kiln_mcp::text::tokens("amp A")[1..]).is_err());
/// ```
pub fn parse_amp(toks: &[Tok]) -> Result<AmpLine, ToolError> {
    let err = |msg: String, col: usize| ToolError::new("E_PARSE", msg, AMP_HINT).at(1, col);
    let mut a = AmpLine {
        sel: String::new(),
        x: f32::NAN,
        pos: false,
    };
    for t in toks {
        match text::kv(&t.text) {
            None if a.sel.is_empty() => a.sel = text::unquote(&t.text),
            Some(("x", v)) => a.x = v.parse().map_err(|_| err(format!("x={v}"), t.col))?,
            Some(("pos", v)) => a.pos = matches!(v, "true" | "on" | "1" | "yes"),
            _ => return Err(err(format!("unexpected '{}'", t.text), t.col)),
        }
    }
    if a.sel.is_empty() || !(a.x.is_finite() && a.x != 0.0 && a.x.abs() <= 10.0) {
        return Err(err("amp needs objects and x=-10..10, not 0".into(), 1));
    }
    Ok(a)
}

/// The inline track of channel group `g` on `id`, else a copy of the file clip's (as a `key`
/// does); `None` when nothing keys it.
fn channel(s: &mut Scene, anim: &Anim, id: kiln_ir::Id, g: Prop) -> Option<(usize, usize)> {
    let at = s.clips.iter().enumerate().find_map(|(ci, c)| {
        c.tracks
            .iter()
            .position(|t| t.target == id && t.prop.group() == g)
            .map(|ti| (ci, ti))
    });
    if at.is_some() {
        return at;
    }
    let mut t = anim
        .tracks
        .get(&id)
        .and_then(|ts| ts.iter().find(|t| t.prop.group() == g))
        .cloned()?;
    t.target = id;
    let ci = match s
        .clips
        .iter()
        .position(|c| c.name == "keys" && c.src.is_none())
    {
        Some(ci) => ci,
        None => {
            let cid = s.alloc_id();
            s.clips.push(Clip {
                id: cid,
                name: "keys".into(),
                src: None,
                bind: vec![],
                tracks: vec![],
                extras: Extras::new(),
            });
            s.clips.len() - 1
        }
    };
    s.clips[ci].tracks.push(t);
    Some((ci, s.clips[ci].tracks.len() - 1))
}

/// Scale one track's values about a baseline: the mean per component (rotation), or the straight
/// line from the first to the last key (`pos=true`, so travel stays). Cubic tangents scale too.
fn scale_track(t: &mut Track, x: f32, line: bool, about: Option<[f32; 3]>) {
    let w = t.width();
    let cubic = t.interp == Interp::Cubic;
    let per = if cubic { 3 * w } else { w };
    let off = if cubic { w } else { 0 };
    let n = t.times.len();
    if n == 0 || w == 0 {
        return;
    }
    let val = |v: &[f32], i: usize, c: usize| v[i * per + off + c];
    let mut base = vec![0f32; n * w];
    for c in 0..w {
        if let Some(r) = about.filter(|_| w == 3) {
            // the rest pose; each key taken the short way round from it, so a mirror of 185°
            // about -175° lands at -175° - 10°, not a whole turn off
            for i in 0..n {
                let v = val(&t.values, i, c);
                let k = ((v - r[c]) / std::f32::consts::TAU).round();
                base[i * w + c] = r[c] + k * std::f32::consts::TAU;
            }
        } else if line {
            let (t0, t1) = (t.times[0], t.times[n - 1]);
            let (a, b) = (val(&t.values, 0, c), val(&t.values, n - 1, c));
            for i in 0..n {
                let u = if t1 > t0 {
                    (t.times[i] - t0) / (t1 - t0)
                } else {
                    0.0
                };
                base[i * w + c] = a + (b - a) * u;
            }
        } else {
            let m = (0..n).map(|i| val(&t.values, i, c)).sum::<f32>() / n as f32;
            for i in 0..n {
                base[i * w + c] = m;
            }
        }
    }
    for i in 0..n {
        for c in 0..w {
            let k = i * per + off + c;
            t.values[k] = base[i * w + c] + (t.values[k] - base[i * w + c]) * x;
            if cubic {
                t.values[i * per + c] *= x;
                t.values[i * per + 2 * w + c] *= x;
            }
        }
    }
}

/// `amp <objects> x=F [pos=true]`: make keyed motion bigger or smaller. Each selected object's
/// rotation keys move `x` times as far from their mean (`x < 0`: from the object's rest `rot=`,
/// so `x=-1` mirrors a swing to the other side of the rest pose, as a wave that swung into the
/// head swings out), and with `pos=true` its position keys
/// move `x` times as far from the straight first-to-last path, so travel stays. This is
/// Blender's Graph Editor Scale (S) with the pivot at the keys' median. A file clip's channel is
/// copied into the inline track first, as `key` does. The review's motion lines suggest `x` from
/// natural ranges (`crate::review`).
///
/// ```
/// use kiln_mcp::{keys, text::tokens};
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube\nobj Arm mesh=m\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// for l in ["key Arm frame=0 rot=10,0,0", "key Arm frame=10 rot=-10,0,0"] {
///     keys::apply(&mut s, &a, &keys::parse(&tokens(l)[1..]).unwrap()).unwrap();
/// }
/// let r = keys::amp(&mut s, &a, &keys::parse_amp(&tokens("amp Ar* x=2")[1..]).unwrap()).unwrap();
/// assert_eq!(r, "amp Arm rot x2");
/// assert!(kiln_lang::print(&s).contains("track keys Arm.rot linear 0:20,0,0 10:-20,0,0"), "{}", kiln_lang::print(&s));
/// // x=-1 mirrors about the rest rot (0 here): 20 -> -20, -20 -> 20
/// keys::amp(&mut s, &a, &keys::parse_amp(&tokens("amp Arm x=-1")[1..]).unwrap()).unwrap();
/// assert!(kiln_lang::print(&s).contains("track keys Arm.rot linear 0:-20,0,0 10:20,0,0"), "{}", kiln_lang::print(&s));
/// ```
pub fn amp(s: &mut Scene, anim: &Anim, a: &AmpLine) -> Result<String, ToolError> {
    let ids = kiln_ir::select(s, &a.sel)
        .map_err(|e| ToolError::new("E_EDIT", format!("amp: {}", e.msg), AMP_HINT))?;
    let mut done = vec![];
    for id in ids {
        let name = s.object(id).map(|o| o.name.clone()).unwrap_or_default();
        let rest = s.object(id).map(|o| o.xf.rot).unwrap_or_default();
        let mut what = vec![];
        for g in [Prop::Rot, Prop::Pos] {
            if g == Prop::Pos && !a.pos {
                continue;
            }
            let Some((ci, ti)) = channel(s, anim, id, g) else {
                continue;
            };
            let t = &mut s.clips[ci].tracks[ti];
            if t.prop == Prop::Quat {
                quat_to_rot(t);
            }
            let about = (a.x < 0.0 && g == Prop::Rot).then_some(rest);
            scale_track(t, a.x, g == Prop::Pos, about);
            what.push(if g == Prop::Pos { "pos" } else { "rot" });
        }
        if !what.is_empty() {
            done.push(format!(
                "amp {name} {} x{}",
                what.join("+"),
                kiln_oracle::report::num(a.x as f64, 2)
            ));
        }
    }
    if done.is_empty() {
        return Err(ToolError::new(
            "E_EDIT",
            format!("amp: no keyed object matches '{}'", a.sel),
            "inspect what=anim lists keyed objects",
        ));
    }
    Ok(done.join(", "))
}
