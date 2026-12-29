//! The scene as it is drawn, for everything that looks at it before a renderer does (`kiln_io::shots`, `views`, `moves`):
//! `code` blocks run, geo graphs evaluated, physics simulated, its shots and camera moves worked out. Rigs, skins, shape
//! keys and visibility belong to a frame: [`crate::shots::World`] has them.
use crate::shots::{Focused, Solved};
use crate::{glb::Assets, load, moves, shots, Error};
use kiln_ir::{math, Id, Interp, MeshSrc, Prop, Scene, Track};
use std::borrow::Cow;

/// A scene as it is drawn, its cameras still as they are written.
pub struct Stage {
    pub s: Scene,
    /// All its animation.
    pub tracks: Vec<Track>,
    /// Its physics is not simulated yet, and [`Assets::quick`] asked not to wait for it.
    pub waits: bool,
}

impl Stage {
    pub fn new(s: &Scene, assets: &mut Assets) -> Result<Stage, Error> {
        let (s, _) = crate::code::lowered(s, assets).map_err(|e| Error::Code(e[0].to_string()))?;
        // things are where they float
        let mut s = crate::water::aboard(graphs(s, assets));
        let mut waits = false;
        if s.has_phys() {
            // no camera waits for particles, and none looks at a sea
            let mut own = s.into_owned();
            for o in &mut own.objects {
                let only = o.phys.as_mut().is_some_and(|p| {
                    (p.particles, p.smoke, p.liquid, p.water) = (None, None, None, None);
                    *p == Default::default()
                });
                if only {
                    o.phys = None;
                }
            }
            s = Cow::Owned(own);
            if s.has_phys() {
                waits = assets.quick && !crate::phys::soon(&s, assets)?;
                if !waits {
                    s = Cow::Owned(crate::phys::bake(&s, assets, crate::phys::Cache::Use)?.scene);
                }
            }
        }
        let s = s.into_owned();
        let mut tracks = vec![];
        for c in &s.clips {
            tracks.extend(load::clip_tracks(&s, c, assets)?.0);
        }
        Ok(Stage { s, tracks, waits })
    }
}

/// `s` with its geo graphs evaluated.
pub(crate) fn graphs<'a>(s: Cow<'a, Scene>, assets: &mut Assets) -> Cow<'a, Scene> {
    if !kiln_geo::has_geo(&s) {
        return s;
    }
    // no cameras here: `disp=` asks where they are, and they ask for this
    let mut mesh = |m: &kiln_ir::Mesh| match &m.src {
        MeshSrc::Ref(r) => load::mesh_data(assets, r).ok(),
        MeshSrc::Prim(p) => Some(crate::prim::build(p)),
        MeshSrc::Inline(d) => Some((**d).clone()),
    };
    Cow::Owned(kiln_geo::lower(&s, &mut mesh).0)
}

/// A [`Stage`] with its cameras in place.
pub struct Film {
    pub stage: Stage,
    /// Where the shots put their cameras.
    pub solved: Vec<Solved>,
    /// Shots with nothing to film, and why.
    pub bad: Vec<(Id, String)>,
    /// What the moves of the cameras amount to.
    pub moves: Vec<Track>,
    /// Focus that follows a thing.
    pub focus: Vec<Track>,
    /// The animation of everything, the cameras too.
    pub all: Vec<Track>,
}

impl Film {
    pub fn new(s: &Scene, assets: &mut Assets) -> Result<Film, Error> {
        let stage = Stage::new(s, assets)?;
        let (solved, bad) = shots::solve_on(&stage, None, assets)?;
        let mut put = stage.s.clone();
        shots::place(&mut put, &solved, &stage.tracks);
        let went = |t: &Track| solved.iter().any(|v| v.goes && v.cam == t.target) && matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat);
        let mut all: Vec<Track> = stage.tracks.iter().filter(|t| !went(t)).cloned().collect();
        let mids = crate::phys::mids(&put, assets)?;
        let moves = moves::tracks(&put, &all, &|id| mids.get(&id).copied().unwrap_or_default());
        over(&mut all, &moves);
        let on: Focused = solved.iter().filter_map(|v| v.lens?.on.map(|(id, p)| (v.cam, id, p))).collect();
        let focus = if on.is_empty() { vec![] } else { crate::focus::keys(&put, &on, &all) };
        all.extend(focus.iter().cloned());
        // what was worked out for the lens
        for v in &solved {
            let Some(l) = v.lens else { continue };
            for (prop, x) in [(Prop::Focus, l.focus), (Prop::Fstop, l.fstop)] {
                if let Some(x) = x.filter(|_| !all.iter().any(|t| t.target == v.cam && t.prop == prop)) {
                    all.push(Track { target: v.cam, prop, interp: Interp::Linear, times: vec![put.timeline.start as f32], values: vec![x as f32] });
                }
            }
        }
        // a camera placed by its shot that does not travel: one key says where it is
        for v in solved.iter().filter(|v| v.goes) {
            let Some(o) = put.object(v.cam).filter(|_| !moves.iter().any(|t| t.target == v.cam)) else { continue };
            let q = math::euler_to_quat(o.xf.rot.map(f64::from)).map(|v| v as f32);
            let mut key = |prop, values: Vec<f32>| {
                all.push(Track { target: o.id, prop, interp: Interp::Linear, times: vec![put.timeline.start as f32], values });
            };
            key(Prop::Pos, o.xf.pos.to_vec());
            key(Prop::Quat, q.to_vec());
        }
        Ok(Film { stage, solved, bad, moves, focus, all })
    }

    /// The tracks of its cameras that are not in the scene.
    pub fn cameras(&self) -> Vec<Track> {
        let own = |t: &&Track| !self.stage.tracks.contains(t);
        self.all.iter().filter(own).cloned().collect()
    }
}

/// `new` instead of what `all` has for the same things.
pub(crate) fn over(all: &mut Vec<Track>, new: &[Track]) {
    all.retain(|o| !new.iter().any(|t| t.target == o.target && (t.prop == o.prop || (t.prop == Prop::Quat && o.prop == Prop::Rot))));
    all.extend(new.iter().cloned());
}

/// `s` with its shots and camera moves as plain places and keys; borrowed when it has none. A shot with nothing to film is an
/// error when the film uses it.
pub fn cameras<'a>(s: Cow<'a, Scene>, assets: &mut Assets) -> Result<Cow<'a, Scene>, Error> {
    let s = moves::things(s, assets);
    if !s.has_shots() && !s.has_moves() {
        return Ok(s);
    }
    let f = Film::new(&s, assets)?;
    let used = |id: Id| s.timeline.shots.iter().any(|c| c.camera == Some(id)) || s.active_camera(s.timeline.start) == Some(id);
    if let Some((id, why)) = f.bad.iter().find(|b| used(b.0)) {
        return Err(Error::Shot(format!("cam {}: {why}", s.object(*id).map_or("?", |o| o.name.as_str()))));
    }
    let mut s = s.into_owned();
    shots::place(&mut s, &f.solved, &f.stage.tracks);
    s = moves::with_keys(s, f.moves, true);
    if !f.focus.is_empty() {
        let id = s.alloc_id();
        s.clips.push(kiln_ir::Clip { id, name: "camera focus".into(), src: None, bind: vec![], tracks: f.focus, extras: Default::default() });
    }
    Ok(Cow::Owned(s))
}

/// The frames `cam` films: its first cut, else the whole timeline.
pub fn cut_of(s: &Scene, cam: Id) -> [i32; 2] {
    let t = &s.timeline;
    let own = t.shots.iter().find(|c| c.camera == Some(cam)).map(|c| [c.start, c.end.max(c.start)]);
    own.unwrap_or([t.start, t.end.max(t.start)])
}
