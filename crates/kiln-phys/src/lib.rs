//! # kiln-phys
//!
//! Simulates a scene's `body` / `cloth` / `joint` lines and bakes the result into plain IR: rigid bodies get
//! per-frame `pos` / `quat` tracks, cloth gets one morph target per kept frame plus a `morph` track. Every
//! consumer (fast, pt, glTF export, the Blender bridge) then plays the same motion with no physics code.
//!
//! * [`lower`] is the one entry point: prepare ([`setup`]), look the inputs up in the cache, simulate
//!   ([`rigid`], then [`cloth`]), bake ([`bake`]). `kiln_io::phys::lowered` calls it with asset loading.
//! * The whole range is simulated from its first frame, always. Frame N is read from the bake, so seeking to N
//!   and playing to N give the same picture.
//! * The cache key is a hash of the prepared inputs (world-space shapes, sampled motion, settings) and
//!   [`VERSION`]. Same inputs, same bytes.
//! * Particles ([`particles`], [`cloud`]) are too many for tracks: they are baked to a file of their own, frame by
//!   frame, and come back as [`Baked::clouds`] beside the scene.
//! * Rigid bodies push cloth, cloth does not push rigid bodies. Soft bodies ([`soft`]) and rigid ones push each other.
//! * Cloth on a skeleton is worn ([`worn`]): it lies on the body that the bones move, and comes back as
//!   [`kiln_ir::Object::worn`].
//!
//! Units: metres, kilograms, seconds, Z-up; `f64` inside, `f32` in the IR.
pub mod arrays;
pub mod bake;
pub mod cache;
pub mod cloth;
pub mod cloud;
pub mod hull;
pub mod lamps;
pub mod mesh;
pub mod particles;
pub mod rays;
pub mod rigid;
pub mod setup;
pub mod soft;
pub mod worn;

use kiln_ir::{Mesh, MeshData, Scene, Track};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Part of the cache key: bump it when the solver's results change.
pub const VERSION: u32 = 2;

/// Why a scene cannot be simulated, and what to do about it.
#[derive(Clone, Debug, PartialEq)]
pub struct PhysError {
    pub msg: String,
    pub hint: String,
}

impl PhysError {
    pub(crate) fn new(msg: impl Into<String>, hint: impl Into<String>) -> PhysError {
        PhysError {
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl std::fmt::Display for PhysError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "physics: {} ({})", self.msg, self.hint)
    }
}

impl std::error::Error for PhysError {}

/// What the simulator needs from its host: mesh data, all clips' tracks (files included) and the track sampler
/// the rest of Kiln uses.
pub struct Host<'a> {
    pub mesh: &'a mut dyn FnMut(&Mesh) -> Result<MeshData, String>,
    pub tracks: Vec<Track>,
    pub sample: &'a dyn Fn(&Track, f32) -> Vec<f32>,
    /// Folder of the bakes; `None` = do not cache.
    pub cache: Option<PathBuf>,
    /// The scene's folder (where `code=` looks for plugins).
    pub dir: PathBuf,
    /// The built-in smoke puffs ([`cloud::PUFFS`] x that many pictures), as a file next to the scene.
    pub puff: Option<String>,
    /// Simulate even when the bake exists, and replace it.
    pub fresh: bool,
    /// The bodies that wear cloth ([`setup::worn`]), and what they wear.
    pub figures: Vec<std::sync::Arc<worn::Figure>>,
    pub dress: Vec<worn::Dress>,
}

/// What happened to one rigid body.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BodyReport {
    pub name: String,
    pub kind: String,
    pub shape: String,
    /// kg (0 for passive and animated bodies).
    pub mass: f64,
    /// First frame it touches something.
    pub contact: Option<i32>,
    /// Frame it came to rest (asleep to the end of the range).
    pub rest: Option<i32>,
    /// Speed at the last frame, m/s.
    pub speed: f64,
}

/// What happened to one cloth.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClothReport {
    pub name: String,
    pub verts: usize,
    pub tris: usize,
    pub substeps: u32,
    pub pinned: usize,
    /// Edge strain at the last frame: mean and largest.
    pub stretch: [f64; 2],
    /// The edge that is stretched the most: its middle in the scene, and how long it is at rest, m.
    #[serde(default)]
    pub tight: ([f64; 3], f64),
    /// Deepest vertex below a collider's surface at any frame's end, m.
    pub depth: f64,
    /// Vertices closer to a collider than twice the thickness at the last frame.
    pub touching: usize,
    /// Edges passing through a triangle of the cloth at the last frame.
    pub crossings: usize,
    /// RMS speed at the last frame, m/s.
    pub speed: f64,
}

/// Two bodies meeting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    /// Scene frame, with its fraction: a bounce falls between two frames.
    pub frame: f64,
    /// Which ones, in [`Report::bodies`].
    pub bodies: [usize; 2],
    /// How fast they came together, m/s.
    pub speed: f64,
    /// Where, m.
    pub at: [f64; 3],
}

/// What happened to one soft body.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoftReport {
    pub name: String,
    /// Points of its mesh, elastic boxes, steps per frame, kg.
    pub points: usize,
    pub boxes: usize,
    pub substeps: u32,
    pub mass: f64,
    /// Volume against its rest volume: the least at any frame's end, and at the last frame.
    pub volume: [f64; 2],
    /// First frame it touches something.
    pub contact: Option<i32>,
    /// Deepest point below a rigid surface over the whole run, m.
    pub depth: f64,
    /// RMS speed at the last frame, m/s.
    pub speed: f64,
    #[serde(skip)]
    pub(crate) touched: bool,
}

/// Summary of a simulation. Nothing in it depends on the machine or the clock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub frames: [i32; 2],
    pub substeps: u32,
    pub bodies: Vec<BodyReport>,
    pub cloths: Vec<ClothReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub softs: Vec<SoftReport>,
    /// Touching pairs at the last frame.
    pub contacts: usize,
    /// Deepest rigid overlap over the whole run (m), its frame and bodies.
    pub depth: f64,
    pub depth_at: Option<(i32, String, String)>,
    /// Deepest rigid overlap at the last frame, m.
    pub rest_depth: f64,
    pub notes: Vec<String>,
    /// Hits of the rigid bodies, in time order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<Hit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub particles: Vec<particles::ParticleReport>,
}

/// Simulated motion, frame by frame over [`Report::frames`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// Per active body: world position and rotation (x, y, z, w) per frame.
    pub bodies: Vec<Vec<[f64; 7]>>,
    /// Per cloth, then per soft body, per frame: positions of the render vertices (all primitives in order), object space.
    /// Then per worn cloth: those of its simulated points.
    pub cloths: Vec<Vec<Vec<[f32; 3]>>>,
}

/// A baked scene.
pub struct Baked {
    /// Plain IR: no physics lines left.
    pub scene: Scene,
    pub report: Report,
    /// Cache key of the inputs.
    pub key: String,
    /// Read from the cache instead of simulated.
    pub cached: bool,
    /// Simulation wall time, ms (0 when cached): rigid, cloth.
    pub ms: [f64; 2],
    /// Particle systems: the scene has an object for each, whose geometry a renderer fills in from here.
    pub clouds: Vec<cloud::Cloud>,
    /// Particle simulation wall time, ms (0 when cached).
    pub particle_ms: f64,
}

/// Is [`lower`] done in a moment: the bake is on the disk, or there are few bodies and no cloth?
pub fn soon(s: &Scene, host: &mut Host) -> Result<bool, PhysError> {
    /// Bodies times frames.
    const FEW: usize = 25_000;
    let set = setup::prepare(s, host)?;
    let hangs = set.cloths.len() + set.softs.len() + set.worn.len();
    if hangs == 0 && set.actives().count() * set.frames() <= FEW {
        return Ok(true);
    }
    let file = format!("{}.bin", cache::key(&set));
    Ok(host.cache.as_ref().is_some_and(|d| d.join(file).exists()))
}

/// Simulate `s` (or read the cached bake) and return it as plain IR. A scene without physics comes back as is.
pub fn lower(s: &Scene, host: &mut Host) -> Result<Baked, PhysError> {
    let set = setup::prepare(s, host)?;
    let key = cache::key(&set);
    let hangs = set.cloths.len() + set.softs.len() + set.worn.len();
    let empty = set.actives().next().is_none() && hangs == 0;
    let path = host
        .cache
        .as_ref()
        .filter(|_| !empty)
        .map(|d| d.join(format!("{key}.bin")));
    let parts = s
        .objects
        .iter()
        .any(|o| o.phys.as_ref().is_some_and(|p| p.particles.is_some()));
    let mut moved = None;
    let mut ms = [0.0; 2];
    let hit = path
        .as_ref()
        .filter(|_| !host.fresh)
        .and_then(|p| cache::read(p, &set));
    let cached = hit.is_some();
    let (motion, mut report) = match hit {
        Some(x) => x,
        None => {
            let t = std::time::Instant::now();
            let (r, softs) = rigid::simulate(&set);
            moved = parts.then(|| r.clone());
            ms[0] = t.elapsed().as_secs_f64() * 1e3;
            let t = std::time::Instant::now();
            let jelly = soft::finish(&set, s, host, &r, &softs)?;
            let (mut motion, mut report) = cloth::simulate(&set, s, host, r)?;
            motion.cloths.extend(jelly);
            for (film, said) in worn::simulate(&set) {
                motion.cloths.push(film);
                report.cloths.push(said);
            }
            ms[1] = t.elapsed().as_secs_f64() * 1e3;
            // the report as the cache returns it (JSON may move the last bit of a float)
            let report: Report = serde_json::to_vec(&report)
                .and_then(|v| serde_json::from_slice(&v))
                .unwrap_or(report);
            if let Some(p) = &path {
                if let Err(e) = cache::write(p, &motion, &report) {
                    eprintln!("note: physics bake not cached: {}: {e}", p.display());
                }
            }
            (motion, report)
        }
    };
    let mut scene = bake::apply(s, host, &set, &motion, &mut report);
    let (mut clouds, mut particle_ms) = (vec![], 0.0);
    if parts {
        (clouds, particle_ms) =
            particles::lower(s, host, &set, &key, moved, &mut scene, &mut report)?;
    }
    Ok(Baked {
        scene,
        clouds,
        particle_ms,
        report,
        key,
        cached,
        ms,
    })
}
