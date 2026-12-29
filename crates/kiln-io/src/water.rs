//! `water` lines on their way to a renderer: the sea's object becomes a speck with a water material, and the renderer
//! gets a [`SeaHost`] that says what to draw there.
use kiln_ir::*;
use kiln_water::wake::{Hull, Mark, LIFE};
use kiln_water::{ocean::Wind, ride::Spot, sheet::Sea, wave::Breaker};
use std::borrow::Cow;
use std::sync::Mutex;

/// A sea and the object that stands for it.
#[derive(Clone, Debug, PartialEq)]
pub struct SeaHost {
    pub host: Id,
    pub name: String,
    /// The object that stands for its drops and mist.
    pub spray: Option<Id>,
    pub water: water::Water,
    /// What goes through it: `kiln_water::sheet::Sea::hulls`.
    pub hulls: Vec<Hull>,
}

/// The sea of a `water` line, as kiln-water makes it.
///
/// ```
/// let w = kiln_ir::water::Water { level: 3.0, ..Default::default() };
/// assert_eq!(kiln_io::water::sea(&w).level, 3.0);
/// ```
pub fn sea(w: &water::Water) -> Sea {
    let wind = Wind {
        speed: w.wind,
        dir: w.dir,
        fetch: w.fetch * 1000.0,
        depth: w.depth,
        chop: w.chop,
        seed: w.seed,
    };
    let waves = w.waves.iter().map(|v| Breaker {
        height: v.height,
        speed: v.speed.unwrap_or(0.0),
        dir: v.dir.unwrap_or(w.dir),
        peel: v.peel,
        tube: v.tube,
        at: v.at,
        time: v.time,
        width: v.width,
        foam: v.foam,
        spray: v.spray,
        seed: v.seed ^ w.seed,
    });
    Sea::new(wind, waves.collect(), w.level)
}

/// `[x, y, z, w]` of something whose own up is `up` and that looks along `to` (its -y), as far as `up` lets it.
fn stand(up: [f64; 3], to: [f64; 3], turn: f64) -> math::Quat {
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let unit = |a: [f64; 3]| {
        let l = dot(a, a).sqrt();
        (l > 1e-9).then(|| a.map(|v| v / l))
    };
    let z = unit(up).unwrap_or([0.0, 0.0, 1.0]);
    let flat = |v: [f64; 3]| unit(std::array::from_fn(|i| v[i] - z[i] * dot(v, z)));
    let y = flat(to)
        .or_else(|| flat([0.0, -1.0, 0.0]))
        .unwrap_or([1.0, 0.0, 0.0])
        .map(|v| -v);
    let x = [
        y[1] * z[2] - y[2] * z[1],
        y[2] * z[0] - y[0] * z[2],
        y[0] * z[1] - y[1] * z[0],
    ];
    let m: math::Mat4 = std::array::from_fn(|r| {
        if r < 3 {
            [x[r], y[r], z[r], 0.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        }
    });
    let (s, c) = (0.5 * turn).sin_cos();
    math::quat_mul(math::mat4_decompose(&m).1, [0.0, 0.0, s, c])
}

/// The way of a thing through the water, for its wake. `spots` = one for each frame from `start` seconds on; what came
/// before is asked from `past` (seconds), or it went straight on as it does at first.
fn hull(
    fl: &water::Float,
    (start, every): (f64, f64),
    spots: &[(Spot, [f64; 3])],
    past: impl Fn(f64) -> Option<Spot>,
) -> Hull {
    let size = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let mut marks: Vec<Mark> = spots
        .iter()
        .map(|(p, up)| Mark {
            rest: p.rest,
            pos: p.pos,
            vel: p.vel,
            flow: p.flow,
            up: up.map(|v| v as f32),
            normal: p.normal,
        })
        .collect();
    // something without a speed of its own: from place to place
    for i in 0..marks.len() {
        let (a, b) = (i.saturating_sub(1), (i + 1).min(marks.len() - 1));
        if size(marks[i].vel) == 0.0 && b > a {
            let t = ((b - a) as f64 * every) as f32;
            marks[i].vel = std::array::from_fn(|c| (spots[b].0.pos[c] - spots[a].0.pos[c]) / t);
        }
    }
    let before = (LIFE / every).ceil() as usize + 1;
    if let Some(m) = marks.first().copied() {
        let old = (1..=before).rev().map(|k| {
            let ago = k as f64 * every;
            let mut o = m;
            match past(start - ago) {
                Some(p) => {
                    (o.rest, o.pos, o.vel, o.normal) = (p.rest, p.pos, p.vel, p.normal);
                    o.flow = p.flow;
                }
                None => {
                    for c in 0..2 {
                        o.rest[c] -= m.vel[c] * ago as f32;
                        o.pos[c] -= m.vel[c] * ago as f32;
                    }
                }
            }
            o
        });
        marks = old.chain(marks.iter().copied()).collect();
    }
    Hull {
        long: fl.size,
        wide: fl.wide.unwrap_or(0.3 * fl.size),
        wake: fl.wake,
        seed: fl.obj.0 as u32 ^ 0x5EA,
        start: start - before as f64 * every,
        every,
        marks,
    }
}

type Found = (Vec<Track>, Vec<Hull>);

/// All that [`floats`] goes by.
#[derive(Clone, PartialEq)]
struct Asked {
    water: water::Water,
    time: (i32, i32, f32),
    /// Place and turn of each thing as they are written, and their keys.
    things: Vec<([f32; 3], [f32; 3], Vec<Track>)>,
}

/// The last answers: every look at a film and each of its poses asks again.
static KEPT: Mutex<Vec<(Asked, Found)>> = Mutex::new(vec![]);

/// Keys for the things that `float` on the water, one for each frame of the timeline, and what makes their wakes.
fn floats(s: &Scene, w: &water::Water) -> Found {
    if w.floats.is_empty() {
        return (vec![], vec![]);
    }
    let goes = |t: &&Track, id: Id| t.target == id && matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat);
    let keys = |id: Id| s.clips.iter().flat_map(|c| &c.tracks).filter(|t| goes(t, id)).cloned().collect();
    let ask = Asked {
        water: w.clone(),
        time: (s.timeline.start, s.timeline.end, s.timeline.fps),
        things: w.floats.iter().filter_map(|f| s.object(f.obj)).map(|o| (o.xf.pos, o.xf.rot, keys(o.id))).collect(),
    };
    let kept = || KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = kept().iter().find(|k| k.0 == ask) {
        return a.1.clone();
    }
    let new = worked_out(s, w);
    // the same question once these keys stand in the scene ([`afloat`], then [`lowered`]): only the wakes are open then
    let mut then = ask.clone();
    for (f, t) in then.water.floats.iter_mut().zip(&mut then.things) {
        f.keyed = true;
        let own: Vec<Track> = new.0.iter().filter(|n| n.target == f.obj).cloned().collect();
        if !own.is_empty() {
            t.2 = own;
        }
    }
    let mut all = kept();
    all.truncate(6);
    all.insert(0, (then, (vec![], new.1.clone())));
    all.insert(0, (ask, new.clone()));
    new
}

fn worked_out(s: &Scene, w: &water::Water) -> Found {
    let (sea, tl) = (sea(w), &s.timeline);
    let frames: Vec<f32> = (tl.start..=tl.end.max(tl.start))
        .map(|f| f as f32)
        .collect();
    let secs = |f: f32| f64::from(f) / f64::from(tl.fps.max(1e-3));
    // the wind sea costs a transform for each frame: once for all that lie on it
    let bobs = w.floats.iter().any(|f| f.wave.is_none());
    let mut out: Vec<Track> = vec![];
    let mut keys: Vec<(Vec<f32>, Vec<f32>)> = vec![Default::default(); w.floats.len()];
    let mut ways: Vec<Vec<(Spot, [f64; 3])>> = vec![vec![]; w.floats.len()];
    let own = |id: Id, p: Prop, f: f32| {
        let t = s
            .clips
            .iter()
            .flat_map(|c| &c.tracks)
            .find(|t| t.target == id && t.prop == p)?;
        Some(crate::extras::sample(t, f))
    };
    for &f in &frames {
        let now = bobs.then(|| sea.at(secs(f)));
        for ((fl, k), way) in w.floats.iter().zip(&mut keys).zip(&mut ways) {
            let Some(o) = s.object(fl.obj) else { continue };
            let up3 = |n: [f32; 3]| {
                let t = f64::from(fl.tilt);
                [
                    f64::from(n[0]) * t,
                    f64::from(n[1]) * t,
                    f64::from(n[2]) * t + 1.0 - t,
                ]
            };
            let (spot, to) = match (fl.wave, &now) {
                (Some(i), _) => {
                    let (a, u) = (water::Float::at(&fl.ahead, f), water::Float::at(&fl.up, f));
                    let Some(r) = sea.rider(secs(f), i as usize, a, u) else {
                        continue;
                    };
                    (r, r.vel.map(f64::from))
                }
                (None, Some(now)) => {
                    let p = own(fl.obj, Prop::Pos, f).unwrap_or_else(|| o.xf.pos.to_vec());
                    let q = match (own(fl.obj, Prop::Quat, f), own(fl.obj, Prop::Rot, f)) {
                        (Some(q), _) => std::array::from_fn(|i| f64::from(q[i])),
                        (_, r) => {
                            let r = r.unwrap_or_else(|| o.xf.rot.to_vec());
                            math::euler_to_quat(std::array::from_fn(|i| f64::from(r[i])))
                        }
                    };
                    let m = math::quat_to_mat3(q);
                    (
                        now.surface(p[0], p[1], fl.size),
                        [-m[0][1], -m[1][1], -m[2][1]],
                    )
                }
                _ => continue,
            };
            let n = up3(spot.normal);
            way.push((spot, n));
            if fl.keyed {
                continue;
            }
            let mut q = stand(n, to, f64::from(fl.turn));
            if let Some(l) = k.1.len().checked_sub(4).map(|i| &k.1[i..]) {
                if (0..4).map(|i| f64::from(l[i]) * q[i]).sum::<f64>() < 0.0 {
                    q = q.map(|v| -v);
                }
            }
            k.0.extend((0..3).map(|i| spot.pos[i] + fl.lift * spot.normal[i]));
            k.1.extend(q.map(|v| v as f32));
        }
    }
    let every = 1.0 / f64::from(tl.fps.max(1e-3));
    let mut hulls = vec![];
    for ((fl, (pos, quat)), way) in w.floats.iter().zip(keys).zip(ways) {
        if fl.wake > 0.0 && way.len() == frames.len() {
            let past = |t: f64| {
                let f = (t / every) as f32;
                let (a, u) = (water::Float::at(&fl.ahead, f), water::Float::at(&fl.up, f));
                sea.rider(t, fl.wave? as usize, a, u)
            };
            hulls.push(hull(fl, (secs(frames[0]), every), &way, past));
        }
        if pos.len() == 3 * frames.len() {
            for (prop, values) in [(Prop::Pos, pos), (Prop::Quat, quat)] {
                out.push(Track {
                    target: fl.obj,
                    prop,
                    interp: Interp::Linear,
                    times: frames.clone(),
                    values,
                });
            }
        }
    }
    (out, hulls)
}

/// The keys of what floats on the sea `out.objects[k]`, instead of those it had.
fn put(out: &mut Scene, k: usize, new: Vec<Track>) {
    if new.is_empty() {
        return;
    }
    let mine = |t: &Track| {
        matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat)
            && new.iter().any(|n| n.target == t.target)
    };
    out.clips
        .iter_mut()
        .for_each(|c| c.tracks.retain(|t| !mine(t)));
    let id = out.alloc_id();
    let name = format!("{} floats", out.objects[k].name);
    out.clips.push(Clip {
        id,
        name,
        src: None,
        bind: vec![],
        tracks: new,
        extras: Extras::new(),
    });
}

/// `s` with keys for what floats, its seas as they were: for whoever must know where things are before the sea is drawn, as
/// the bones of a figure on a boat. [`lowered`] afterwards keeps these keys.
///
/// ```
/// let t = "kiln 1\nscene s\ntimeline fps=30 frames=0..9\nmesh box cube\nobj Board mesh=box\nwater Sea\nwave Sea height=5\nfloat Board on=Sea ahead=9\n";
/// let s = kiln_lang::parse(t).unwrap();
/// let on = kiln_io::water::afloat(&s);
/// assert!(on.clips[0].tracks.len() == 2 && on.objects[1].phys.is_some());
/// let ((a, x), (b, y)) = (kiln_io::water::lowered(&s), kiln_io::water::lowered(&on));
/// assert!(a.clips[0].tracks == b.clips[0].tracks && b.clips.len() == 1 && x[0].hulls == y[0].hulls);
/// ```
pub fn afloat(s: &Scene) -> Cow<'_, Scene> {
    let on = |o: &Object| {
        let w = o.phys.as_ref().and_then(|p| p.water.as_ref());
        w.is_some_and(|w| w.floats.iter().any(|f| !f.keyed))
    };
    let mut out = Cow::Borrowed(s);
    for k in 0..s.objects.len() {
        let Some(w) = s.objects[k].phys.as_ref().and_then(|p| p.water.as_ref()) else {
            continue;
        };
        if !on(&s.objects[k]) {
            continue;
        }
        let (new, _) = floats(s, w);
        let out = out.to_mut();
        put(out, k, new);
        let w = out.objects[k].phys.as_mut().and_then(|p| p.water.as_mut());
        w.into_iter()
            .flat_map(|w| &mut w.floats)
            .for_each(|f| f.keyed = true);
    }
    out
}

/// `s` without `water` lines, and its seas. What floats on them gets its keys.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nwater Sea wind=9\n").unwrap();
/// let (low, seas) = kiln_io::water::lowered(&s);
/// assert_eq!((seas[0].name.as_str(), seas[0].water.wind), ("Sea", 9.0));
/// assert!(low.objects[0].phys.is_none() && low.materials[0].transmission == 1.0);
///
/// // a boat bobs where it is, a board goes with the wave
/// let t = "kiln 1\nscene s\ntimeline fps=30 frames=0..30\nmesh box cube\nobj Boat mesh=box pos=40,9,0 rot=0,0,30\nobj Board mesh=box\n\
///          water Sea wind=6\nwave Sea height=5 dir=0 peel=-6\nfloat Boat on=Sea size=6\nfloat Board on=Sea ahead=9 up=0.4\n";
/// let s = kiln_lang::parse(t).unwrap();
/// let (low, _) = kiln_io::water::lowered(&s);
/// let c = &low.clips[0];
/// let at = |k: usize, i: usize| &c.tracks[k].values[3 * i..3 * i + 3];
/// assert!((at(0, 30)[0] - 40.0).abs() < 0.05 && (at(0, 30)[1] - 9.0).abs() < 0.05 && at(0, 0)[2] != at(0, 30)[2]);
/// assert!(at(2, 30)[0] > at(2, 0)[0] + 7.0 && at(2, 30)[1] < at(2, 0)[1] - 5.0);
/// ```
pub fn lowered(s: &Scene) -> (Cow<'_, Scene>, Vec<SeaHost>) {
    let has = |o: &Object| o.phys.as_ref().is_some_and(|p| p.water.is_some());
    if !s.objects.iter().any(has) {
        return (Cow::Borrowed(s), vec![]);
    }
    let mut out = s.clone();
    let mut seas = vec![];
    for k in 0..out.objects.len() {
        let Some(water) = out.objects[k].phys.as_mut().and_then(|p| p.water.take()) else {
            continue;
        };
        let (new, hulls) = floats(s, &water);
        put(&mut out, k, new);
        if out.objects[k].phys.as_deref() == Some(&phys::Phys::default()) {
            out.objects[k].phys = None;
        }
        let (host, name) = (out.objects[k].id, out.objects[k].name.clone());
        let mut m = Material::new(host, &format!("{name}.water"));
        (m.base, m.rough, m.metal, m.ior, m.transmission) = ([1.0; 4], 0.03, 0.0, 1.333, 1.0);
        m.cull = false;
        let speck = speck(&mut out, m, format!("{name}.water"));
        let o = &mut out.objects[k];
        o.kind = speck;
        let look = (o.visible, o.shadow, o.camera, o.shadow_catcher, o.holdout);
        // keys of its place move what hangs on it, never the water
        if !s.objects.iter().any(|o| o.parent == Some(host)) {
            let idle = |t: &Track| t.target == host && t.prop != Prop::Vis;
            out.clips.iter_mut().for_each(|c| c.tracks.retain(|t| !idle(t)));
        }
        // drops and mist: an object of their own, as they are no water to look through
        let drops = !hulls.is_empty() || water.waves.iter().any(|w| w.spray > 0.0);
        let spray = drops.then(|| {
            let mut m = Material::new(host, &format!("{name}.spray"));
            (m.base, m.rough, m.specular, m.metal) = ([1.0; 4], 1.0, 0.0, 0.0);
            m.cull = false;
            m.alpha = AlphaMode::Blend;
            let kind = self::speck(&mut out, m, format!("{name}.spray"));
            let id = out.alloc_id();
            let mut o = Object::new(id, &format!("{name}.spray"));
            o.kind = kind;
            o.parent = Some(host); // the lamps of the sea are its lamps
            (o.visible, o.shadow, o.camera, o.shadow_catcher, o.holdout) = look;
            out.objects.push(o);
            id
        });
        seas.push(SeaHost {
            host,
            name,
            spray,
            water: *water,
            hulls,
        });
    }
    (Cow::Owned(out), seas)
}

/// [`afloat`] for a scene at hand: a copy only when something floats.
pub fn aboard(s: Cow<'_, Scene>) -> Cow<'_, Scene> {
    let on = match afloat(&s) {
        Cow::Owned(o) => Some(o),
        _ => None,
    };
    on.map_or(s, Cow::Owned)
}

/// `s` for its simulation alone: what floats has its keys, and there is no sea to fall on.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nwater Sea\n").unwrap();
/// assert!(s.has_phys() && !kiln_io::water::without(&s).has_phys());
/// ```
pub fn without(s: &Scene) -> Cow<'_, Scene> {
    let (mut s, seas) = lowered(s);
    if !seas.is_empty() {
        hide(&seas, s.to_mut());
    }
    s
}

/// For files, which cannot hold a sea: its specks go.
pub fn hide(all: &[SeaHost], s: &mut Scene) {
    let is = |o: &&mut Object| all.iter().any(|w| w.host == o.id || w.spray == Some(o.id));
    s.objects.iter_mut().filter(is).for_each(|o| o.visible = false);
}

/// A mesh too small to see, which every exporter accepts; renderers put the real one in its place.
fn speck(out: &mut Scene, mut m: Material, name: String) -> ObjKind {
    let mat = out.alloc_id(); // (not the one it came with)
    m.id = mat;
    out.materials.push(m);
    let e = 1e-6;
    let prim = PrimData {
        positions: vec![[0.0; 3], [e, 0.0, 0.0], [0.0, e, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 3],
        uv0: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let mesh = out.alloc_id();
    out.meshes.push(Mesh {
        id: mesh,
        name,
        src: MeshSrc::Inline(Box::new(MeshData { prims: vec![prim] })),
        mats: vec![mat],
        targets: vec![],
        extras: Extras::new(),
    });
    ObjKind::Mesh(MeshInst {
        mesh,
        skin: None,
        morph: vec![],
        outline: None,
    })
}
