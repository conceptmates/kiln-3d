//! Simulated things as they are drawn: `inspect frames=` reads baked positions, not the scene before the simulation.
use crate::out::ToolError;
use crate::view::{Left, View};
use kiln_io::glb::Assets;
use kiln_ir::math::{mat4_affine_inverse, Mat4};
use kiln_ir::{Id, MeshSrc, ObjKind, Object, Prop, Scene};
use kiln_oracle::bvh::Aabb;
use kiln_oracle::geo::xform;
use kiln_oracle::{report::num, Anim, CamView, Geo, MeshCache};
use kiln_phys::cloud::Cloud;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Instant;

/// A scene after its simulation, as every renderer gets it.
pub struct Bake {
    scene: Scene,
    anim: Anim,
    clouds: Vec<Cloud>,
    cache: MeshCache,
    rigs: crate::riglower::RigCache,
    dir: PathBuf,
    /// First simulated frame: joints are given in the world as it is there.
    start: i32,
    /// How long it took, s (reading an earlier bake: next to nothing).
    pub secs: f64,
}

impl Bake {
    /// Simulate `s`, or read the bake that the last render or inspect kept in `dir`. Without its liquids: nothing asks
    /// here where they are, and they take longest.
    pub fn new(s: &Scene, dir: &Path) -> Result<Bake, ToolError> {
        let t = Instant::now();
        let mut assets = Assets::new(dir);
        let (mut scene, clouds) = kiln_io::phys::lowered_all(&kiln_io::liquid::without(s), &mut assets).map(|(s, c)| (s.into_owned(), c)).map_err(|e| {
            ToolError::new(
                "E_PHYS",
                e.to_string(),
                "inspect what=help sel=physics,body,cloth,particles",
            )
        })?;
        // nothing stands where a sea is
        kiln_io::water::hide(&assets.seas, &mut scene);
        let anim = Anim::load(&scene, &mut assets);
        Ok(Bake {
            start: kiln_phys::setup::span(s)[0],
            anim,
            clouds,
            cache: MeshCache::new(dir),
            rigs: Default::default(),
            dir: dir.to_path_buf(),
            secs: t.elapsed().as_secs_f64(),
            scene,
        })
    }

    /// World matrices at a frame.
    pub fn pose(&self, frame: i32) -> HashMap<Id, Mat4> {
        self.anim.pose(&self.scene, frame as f32)
    }

    /// Everything at a frame, cloth in its folds.
    pub fn geo(&mut self, frame: i32) -> Geo {
        let mut s = self.scene.clone();
        for m in &mut s.meshes {
            let host = self.scene.objects.iter().find(
                |o| matches!(&o.kind, ObjKind::Mesh(i) if i.mesh == m.id && !i.morph.is_empty()),
            );
            let w = host.and_then(|o| weights(&self.anim, o.id, frame));
            if let (Some(w), MeshSrc::Inline(d)) = (w, &mut m.src) {
                for p in &mut d.prims {
                    let at = bent(p, &w);
                    p.positions = at;
                    p.targets.clear();
                }
            }
        }
        // a camera or lamp that a constraint turns to a thing: to where the simulation took it
        let (s, _) =
            crate::riglower::lowered(&s, &self.dir, &self.anim, frame as f32, &mut self.rigs);
        Geo::build(&s, &self.anim, &mut self.cache, frame)
    }

    /// Everything at a frame and the camera that films it.
    pub(crate) fn view(&mut self, frame: i32) -> View {
        let geo = Arc::new(self.geo(frame));
        let cam = CamView::active(&self.scene, &self.anim, &geo.world, frame);
        View { frame, geo, cam }
    }

    /// Who of `ids` leaves the picture: [`crate::view::leaves`].
    pub(crate) fn leaves(&self, geo: &Geo, ids: &[Id], span: (i32, i32)) -> Vec<Left> {
        crate::view::leaves(&self.scene, &self.anim, geo, ids, span)
    }

    /// `f1 c=0,0,1.5 size=1,0.1,1 | f12 ..` of a cloth or a soft body, `f1 812 alive x=-4..4 ..` of particles, the point a joint holds;
    /// `None` for a thing whose pose says it all.
    pub fn line(&self, o: &Object, frames: &[i32]) -> Option<String> {
        let ph = o.phys.as_ref()?;
        let mut out = vec![];
        if ph.bends() {
            out.push(each(frames, |f| self.cloth(o.id, f)));
        }
        for c in self.clouds.iter().filter(|c| c.name == o.name) {
            out.push(each(frames, |f| match c.at(f as f64) {
                Ok(p) if p.is_empty() => "none alive".into(),
                Ok(p) => {
                    let mut b = Aabb::EMPTY;
                    (0..p.len()).for_each(|i| b.grow([p.pos[0][i], p.pos[1][i], p.pos[2][i]]));
                    let r = |a: usize| format!("{}..{}", short(b.min[a]), short(b.max[a]));
                    format!("{} alive x={} y={} z={}", p.len(), r(0), r(1), r(2))
                }
                Err(e) => e,
            }));
        }
        for j in &ph.joints {
            let to = j.to.and_then(|i| self.scene.object(i));
            // `at` is a point of the world at the start; from there on it moves with the body
            let own = j.at.and_then(|p| {
                let m = mat4_affine_inverse(self.pose(self.start).get(&o.id)?)?;
                Some(xform(&m, p))
            });
            let at = each(frames, |f| match self.pose(f).get(&o.id) {
                Some(m) => v3(xform(m, own.unwrap_or_default())),
                None => "-".into(),
            });
            let to = to.map_or("the world".to_string(), |t| t.name.clone());
            out.push(format!("{} to {to} at {at}", j.kind.name()));
        }
        (!out.is_empty()).then(|| out.join("; "))
    }

    fn cloth(&self, id: Id, frame: i32) -> String {
        let at = || {
            let ObjKind::Mesh(mi) = &self.scene.object(id)?.kind else {
                return None;
            };
            let MeshSrc::Inline(d) = &self.scene.mesh(mi.mesh)?.src else {
                return None;
            };
            let w = weights(&self.anim, id, frame).unwrap_or_default();
            let m = *self.pose(frame).get(&id)?;
            let mut b = Aabb::EMPTY;
            for p in &d.prims {
                bent(p, &w).into_iter().for_each(|x| b.grow(xform(&m, x)));
            }
            let mid = std::array::from_fn(|i| 0.5 * (b.min[i] + b.max[i]));
            let size = std::array::from_fn(|i| b.max[i] - b.min[i]);
            Some(format!("c={} size={}", v3(mid), v3(size)))
        };
        at().unwrap_or_else(|| "-".into())
    }
}

/// A simulation on a thread of its own.
pub(crate) struct Running {
    pub rev: u64,
    pub since: Instant,
    done: Receiver<Result<Bake, ToolError>>,
}

impl Running {
    pub fn new(s: &Scene, dir: &Path) -> Result<Running, ToolError> {
        let (to, done) = channel();
        let (rev, s, dir) = (s.rev, s.clone(), dir.to_path_buf());
        std::thread::Builder::new()
            .name("simulate".into())
            // nobody waits any more: the bake is on disk for the next one who asks
            .spawn(move || drop(to.send(Bake::new(&s, &dir))))
            .map_err(|e| ToolError::new("E_PHYS", format!("no thread: {e}"), "try again"))?;
        Ok(Running {
            rev,
            since: Instant::now(),
            done,
        })
    }

    /// The result, once; `None` if it is not there at `till`.
    pub fn wait(&self, till: Instant) -> Option<Result<Bake, ToolError>> {
        let left = till.saturating_duration_since(Instant::now());
        match self.done.recv_timeout(left) {
            Ok(r) => Some(r),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Err(ToolError::new(
                "E_PHYS",
                "the simulation broke off",
                "change the physics lines, or report this",
            ))),
        }
    }

    /// Not done yet. A result that is there is thrown away.
    pub fn goes_on(&self) -> bool {
        self.wait(Instant::now()).is_none()
    }
}

/// Everything whose place or shape the simulation decides: what it moves, what hangs on that or turns to it.
///
/// ```
/// let s = kiln_lang::parse("scene x\nmesh b sphere r=1\nobj Ball mesh=b\nobj Hat parent=Ball\nobj Box mesh=b\nbody Ball active").unwrap();
/// let r = kiln_mcp::baked::reached(&s);
/// let by = |n: &str| r.contains(&s.objects.iter().find(|o| o.name == n).unwrap().id);
/// assert!(by("Ball") && by("Hat") && !by("Box"));
/// ```
pub fn reached(s: &Scene) -> HashSet<Id> {
    let all = s.objects.iter();
    let mut r: HashSet<Id> = all.filter(|o| simulated(o)).map(|o| o.id).collect();
    if r.is_empty() {
        return r;
    }
    // constraints name their target in text: any of them may be about a simulated thing
    let tied = |o: &&Object| !o.cons.is_empty() || !o.rig.is_empty();
    r.extend(s.objects.iter().filter(tied).map(|o| o.id));
    let refs = s.refs();
    loop {
        let n = r.len();
        for (of, to, _) in &refs {
            if r.contains(to) {
                r.insert(*of);
            }
        }
        if r.len() == n {
            return r;
        }
    }
}

/// Is this moved by the simulation?
pub fn simulated(o: &Object) -> bool {
    o.phys.as_ref().is_some_and(|p| {
        p.cloth.is_some()
            || p.particles.is_some()
            || p.body.as_ref().is_some_and(|b| b.kind.falls())
    })
}

fn short(x: f32) -> String {
    num(x as f64, 2)
}

fn v3(p: [f32; 3]) -> String {
    p.map(short).join(",")
}

fn each(frames: &[i32], at: impl Fn(i32) -> String) -> String {
    let v: Vec<String> = frames.iter().map(|f| format!("f{f} {}", at(*f))).collect();
    v.join(" | ")
}

/// How much of each morph target shows at `frame`.
fn weights(a: &Anim, id: Id, frame: i32) -> Option<Vec<f32>> {
    let t = a.tracks.get(&id)?.iter().find(|t| t.prop == Prop::Morph)?;
    Some(kiln_io::extras::sample(t, frame as f32))
}

/// The points of a part with its morph targets applied.
fn bent(p: &kiln_ir::PrimData, w: &[f32]) -> Vec<[f32; 3]> {
    let mut v = p.positions.clone();
    for (t, w) in p.targets.iter().zip(w).filter(|x| *x.1 != 0.0) {
        for (v, d) in v.iter_mut().zip(&t.positions) {
            (0..3).for_each(|i| v[i] += w * d[i]);
        }
    }
    v
}
