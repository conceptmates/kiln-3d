//! Liquid (`liquid` lines): simulated by kiln-fluid between the scene's meshes, kept in the project's cache, and handed to
//! the renderer beside the scene as one closed surface per frame ([`Flow`]). The scene itself gets a box in its place.
use crate::gas::{shape, shape_of, Shape};
use crate::glb::Assets;
use crate::{load, Error};
use kiln_fluid::liquid::{Liquid as What, Pool, Tap};
use kiln_fluid::puddle::{puddles, Lying};
use kiln_fluid::surface::{normals, skin, Skin};
use kiln_fluid::wall::{Pose, Wall};
use kiln_ir::liquid::{Liquid, What as Kind};
use kiln_ir::*;
use kiln_phys::cache::Hash;
use rayon::prelude::*;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

type V3 = [f32; 3];

/// Bytes all kept liquids of a project may have together; the oldest go first.
const LIMIT: u64 = 512 << 20;
/// Seconds a full vessel stands still before the first frame, up to five times that until its drops are slower than this, m/s.
const REST: f32 = 0.6;
const CALM: f32 = 0.02;

/// One liquid over the frames.
#[derive(Clone, Debug)]
pub struct Flow {
    /// The object that holds its surface, in the world's own place: the one of the `liquid` line keeps its place and children.
    pub object: Id,
    /// The object of the `liquid` line.
    pub line: Id,
    pub name: String,
    /// Timeline frame of the first surface; before and after, the first and the last one hold.
    pub start: i32,
    /// Its surface in the world, frame by frame.
    pub frames: Vec<Arc<Skin>>,
    /// What the user should know: how long it took and what it takes on the disk.
    pub note: Option<String>,
    /// Things of clear glass that it touches, and the thin clear film that stands for each in Kiln's `fast` ([`FILM`]).
    pub films: Vec<(Id, Id)>,
    /// The names of its surface and of its films, and which of them cast shadows, are seen by the camera, catch shadows or
    /// cut a hole: the scene as it is written does not know them.
    pub flags: Vec<(String, [bool; 4])>,
    /// All clear glass that some of it is in or at.
    wet: Vec<Id>,
}

/// A note that was told before, without what is said once: how long the simulation took.
///
/// ```
/// use kiln_io::liquid::again;
/// let long = "liquid W: simulated in 2.0 s, 1.0 MB kept until something it depends on changes";
/// assert_eq!(again(long), None);
/// assert_eq!(again(&format!("{long}; 6 % ran out of its box (size=)")).unwrap(), "liquid W: 6 % ran out of its box (size=)");
/// assert_eq!(again("liquid W: 6 % ran out of its box (size=)").unwrap(), "liquid W: 6 % ran out of its box (size=)");
/// ```
pub fn again(note: &str) -> Option<String> {
    let Some((name, says)) = note.split_once(": ").filter(|n| n.1.starts_with("simulated in ")) else { return Some(note.into()) };
    says.split_once("; ").map(|s| format!("{name}: {}", s.1))
}

/// Ends the names of the films. `fast` looks through glass to the first thing that is not glass, so water behind real
/// glass is not there; behind a film that only reflects it is. Whatever else draws the scene leaves the films out.
pub const FILM: &str = ".film";
/// What a film gives back of the light: a face of glass, a little more than straight on for its edges.
const GIVES_BACK: f32 = 0.05;

impl Flow {
    /// Whether it is drawn like `o`: only what is said about it may differ.
    pub fn same(&self, o: &Flow) -> bool {
        let frame = |(a, b): (&Arc<Skin>, &Arc<Skin>)| Arc::ptr_eq(a, b) || a == b;
        (self.object, self.line, self.start) == (o.object, o.line, o.start)
            && (&self.name, &self.films, &self.flags) == (&o.name, &o.films, &o.flags)
            && self.frames.len() == o.frames.len()
            && self.frames.iter().zip(&o.frames).all(frame)
    }

    /// The surface at a time in frames.
    pub fn at(&self, frame: f64) -> &Arc<Skin> {
        let i = (frame.round() as i64 - i64::from(self.start)).clamp(0, self.frames.len() as i64 - 1);
        &self.frames[i as usize]
    }
}

/// `s` without its `liquid` lines, for what cannot draw them: nothing is simulated for it.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nliquid W pour=0.1\n").unwrap();
/// assert!(s.has_phys() && !kiln_io::liquid::without(&s).has_phys());
/// ```
pub fn without(s: &Scene) -> std::borrow::Cow<'_, Scene> {
    let wet = |o: &Object| o.phys.as_ref().is_some_and(|p| p.liquid.is_some());
    if !s.objects.iter().any(wet) {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut s = s.clone();
    s.objects.iter_mut().filter(|o| wet(o)).for_each(|o| o.phys = None);
    std::borrow::Cow::Owned(s)
}

/// For what cannot draw the surfaces: their box would be a block there.
pub fn hide(all: &[Flow], s: &mut Scene) {
    s.objects.iter_mut().filter(|o| all.iter().any(|g| g.object == o.id || g.films.iter().any(|f| f.1 == o.id))).for_each(|o| o.visible = false);
}

/// Whether light goes through `m` hardly changed: plain, smooth glass.
fn clear(m: &Material) -> bool {
    m.transmission >= 0.5 && m.rough <= 0.15 && m.base[..3].iter().all(|c| *c >= 0.75) && m.alpha == AlphaMode::Opaque && m.graph.is_none() && m.tex.is_empty() && m.volume.is_none()
}

/// The materials of what is seen of an object, slot by slot.
fn mats(s: &Scene, o: &Object) -> Vec<Id> {
    let ObjKind::Mesh(mi) = &o.kind else { return vec![] };
    let of = s.mesh(mi.mesh).map_or(&[][..], |m| &m.mats);
    (0..of.len().max(o.mats.len())).map(|i| o.mats.get(i).copied().unwrap_or_else(|| of[i])).collect()
}

/// The look of a liquid without `mat=`.
///
/// ```
/// let m = kiln_io::liquid::look(kiln_ir::Id(1), "W", kiln_ir::liquid::What::Water);
/// assert!(m.transmission == 1.0 && m.ior < 1.34);
/// ```
pub fn look(id: Id, name: &str, what: Kind) -> Material {
    let mut m = Material::new(id, name);
    let (base, rough, ior, through) = match what {
        Kind::Water => ([1.0, 1.0, 1.0], 0.0, 1.333, 1.0),
        Kind::Milk => ([0.93, 0.91, 0.85], 0.15, 1.35, 0.0),
        Kind::Oil => ([0.95, 0.8, 0.22], 0.0, 1.47, 1.0),
        Kind::Honey => ([0.93, 0.5, 0.06], 0.02, 1.49, 1.0),
    };
    m.base = [base[0], base[1], base[2], 1.0];
    (m.rough, m.ior, m.transmission) = (rough, ior, through);
    m
}

/// A thing in the way: its triangles in its own turned space, and where that is in each frame.
struct Thing {
    id: Id,
    tris: Vec<[V3; 3]>,
    poses: Vec<Pose>,
}

/// The turn and place in a world matrix, without its scale.
fn pose(m: &math::Mat4) -> Pose {
    let col = |j: usize| [m[0][j], m[1][j], m[2][j]];
    let unit = |v: [f64; 3]| {
        let l = v.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-30);
        v.map(|x| x / l)
    };
    let x = unit(col(0));
    let y = col(1);
    let d: f64 = (0..3).map(|i| x[i] * y[i]).sum();
    let y = unit(std::array::from_fn(|i| y[i] - d * x[i]));
    let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    std::array::from_fn(|i| [x[i] as f32, y[i] as f32, z[i] as f32, m[i][3] as f32])
}

fn world(m: &math::Mat4, p: V3) -> V3 {
    let p = p.map(f64::from);
    std::array::from_fn(|i| (m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3]) as f32)
}

fn back(m: &Pose, p: V3) -> V3 {
    let e: V3 = std::array::from_fn(|i| p[i] - m[i][3]);
    std::array::from_fn(|i| m[0][i] * e[0] + m[1][i] * e[1] + m[2][i] * e[2])
}

fn bounds(p: impl Iterator<Item = V3>) -> (V3, V3) {
    p.fold(([f32::MAX; 3], [f32::MIN; 3]), |b, p| (std::array::from_fn(|a| b.0[a].min(p[a])), std::array::from_fn(|a| b.1[a].max(p[a]))))
}

const MAGIC: &[u8; 8] = b"KILNLIQ5";

/// A surface as bytes: places on a grid of 65535 steps, everything as the difference to the one before.
fn pack(s: &Skin) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 * s.pos.len() + 16 * s.quads.len() + 24);
    let mut word = |v: u32| out.extend(v.to_le_bytes());
    word(s.pos.len() as u32);
    word(s.quads.len() as u32);
    if s.pos.is_empty() {
        return out;
    }
    let (lo, hi) = bounds(s.pos.iter().copied());
    let step = (0..3).map(|a| hi[a] - lo[a]).fold(1e-9, f32::max) / 65535.0;
    lo.iter().chain([&step]).for_each(|v| word(v.to_bits()));
    let mut last = [0u32; 4];
    for q in &s.quads {
        (0..4).for_each(|k| word(q[k].wrapping_sub(last[k])));
        last = *q;
    }
    let mut last = [0u16; 3];
    for p in &s.pos {
        let q: [u16; 3] = std::array::from_fn(|a| ((p[a] - lo[a]) / step).round() as u16);
        (0..3).for_each(|a| out.extend(q[a].wrapping_sub(last[a]).to_le_bytes()));
        last = q;
    }
    out
}

fn unpack(r: &mut impl Read) -> Option<Skin> {
    let mut b = [0; 4];
    let mut word = |r: &mut dyn Read| -> Option<u32> {
        r.read_exact(&mut b).ok()?;
        Some(u32::from_le_bytes(b))
    };
    let (n, m) = (word(r)? as usize, word(r)? as usize);
    let mut s = Skin::default();
    if n == 0 {
        return Some(s);
    }
    if n > 1 << 24 || m > 1 << 25 {
        return None;
    }
    let mut head = [0.0f32; 4];
    for v in &mut head {
        *v = f32::from_bits(word(r)?);
    }
    let mut raw = vec![0u8; 16 * m + 6 * n];
    r.read_exact(&mut raw).ok()?;
    let (quads, pos) = raw.split_at(16 * m);
    let mut last = [0u32; 4];
    for q in quads.as_chunks::<16>().0 {
        for (k, w) in q.as_chunks::<4>().0.iter().enumerate() {
            last[k] = last[k].wrapping_add(u32::from_le_bytes(*w));
        }
        if last.iter().any(|i| *i as usize >= n) {
            return None;
        }
        s.quads.push(last);
    }
    let mut last = [0u16; 3];
    for p in pos.as_chunks::<6>().0 {
        for (a, w) in p.as_chunks::<2>().0.iter().enumerate() {
            last[a] = last[a].wrapping_add(u16::from_le_bytes(*w));
        }
        s.pos.push(std::array::from_fn(|a| head[a] + f32::from(last[a]) * head[3]));
    }
    s.normal = normals(&s);
    Some(s)
}

/// What a simulation has to say, however often its liquid is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Told {
    /// The share of its drops that ran out of the box.
    lost: f32,
    /// How much came out for each litre that was to come.
    came: f32,
    /// Frames in which drops were held back.
    slowed: u32,
}

impl Told {
    fn says(&self, x: &Liquid) -> String {
        let mut t = String::new();
        if self.lost > 0.01 {
            t += &format!("; {:.0} % ran out of its box (size=)", 100.0 * self.lost);
        }
        if (self.came - 1.0).abs() > 0.1 {
            t += &format!("; {:.3} litres came out for pour={}: so wide an opening gives whole layers of drops, smaller radius= or more drops=", x.pour * self.came, x.pour);
        }
        if self.slowed > 0 {
            t += &format!("; in {} frame{} it wanted to go faster than drops this small can: fewer drops=", self.slowed, if self.slowed == 1 { "" } else { "s" });
        }
        t
    }
}

/// Keep `frames` and what is to be told; returns the bytes of the file.
fn write(path: &Path, frames: &[Vec<u8>], told: Told) -> std::io::Result<u64> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let all = || -> std::io::Result<u64> {
        let mut w = flate2::write::ZlibEncoder::new(std::io::BufWriter::new(std::fs::File::create(&tmp)?), flate2::Compression::fast());
        w.write_all(MAGIC)?;
        w.write_all(&(frames.len() as u32).to_le_bytes())?;
        for v in [told.lost.to_bits(), told.came.to_bits(), told.slowed] {
            w.write_all(&v.to_le_bytes())?;
        }
        frames.iter().try_for_each(|f| w.write_all(f))?;
        w.finish()?.flush()?;
        std::fs::rename(&tmp, path)?;
        Ok(std::fs::metadata(path)?.len())
    };
    // half a file is of no use to anybody
    all().inspect_err(|_| drop(std::fs::remove_file(&tmp)))
}

/// The liquids that were not used for longest go until all have `limit` bytes or less; the scene's own (`keep`) stay.
fn tidy(dir: &Path, keep: &[PathBuf], limit: u64) {
    let mut old: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("liquid-") // what a run that was stopped left half written too
        })
        .filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, e.path(), m.len()))))
        .collect();
    old.sort();
    let mut all: u64 = old.iter().map(|o| o.2).sum();
    for (_, p, n) in old {
        if all > limit && !keep.contains(&p) && std::fs::remove_file(&p).is_ok() {
            all -= n;
        }
    }
}

/// The surfaces in a file, and what is to be told.
fn read(path: &Path, frames: usize) -> Option<(Vec<Arc<Skin>>, Told)> {
    let mut r = flate2::read::ZlibDecoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let mut m = [0; 24];
    r.read_exact(&mut m).ok()?;
    if m[..8] != MAGIC[..] || m[8..12] != (frames as u32).to_le_bytes() {
        return None;
    }
    let all = (0..frames).map(|_| unpack(&mut r).map(Arc::new)).collect::<Option<_>>()?;
    // used now: the last to go
    let _ = std::fs::File::options().append(true).open(path).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    let word = |i: usize| u32::from_le_bytes([m[i], m[i + 1], m[i + 2], m[i + 3]]);
    Some((all, Told { lost: f32::from_bits(word(12)), came: f32::from_bits(word(16)), slowed: word(20) }))
}

/// Objects of `s` that can stand in the way: what is seen, has a surface and is no figure's skin. `written` is the scene as it
/// was before its physics, which adds stand-ins for what particles copy.
fn all_meshes(s: &Scene, written: &Scene) -> Vec<Id> {
    let air = |o: &Object| {
        let ObjKind::Mesh(mi) = &o.kind else { return true };
        mi.skin.is_some() || o.armature.is_some() || s.obj_mats(o).iter().any(|i| s.material(*i).is_some_and(|m| m.volume.is_some()))
    };
    let own = |o: &Object| written.object(o.id).is_some_and(|w| w.phys.as_ref().is_none_or(|p| p.particles.is_none()));
    s.objects.iter().filter(|o| o.visible && own(o) && !air(o)).map(|o| o.id).collect()
}

/// A liquid that is ready to be drawn.
struct Made {
    frames: Vec<Arc<Skin>>,
    note: Option<String>,
    /// Clear glass that some of it is in or at.
    wet: Vec<Id>,
    /// Where it is kept, when it was made or read now.
    path: Option<PathBuf>,
}

/// The things of clear glass in whose box a part of a surface is at some time.
fn wet(s: &Scene, things: &[Thing], frames: &[Arc<Skin>]) -> Vec<Id> {
    let glass = |q: &&Thing| {
        let m = s.object(q.id).filter(|o| o.visible).map_or(vec![], |o| mats(s, o));
        !m.is_empty() && m.iter().all(|i| s.material(*i).is_some_and(clear))
    };
    let touched = |q: &&Thing| {
        let (lo, hi) = bounds(q.tris.iter().flatten().copied());
        let inside = |p: V3| (0..3).all(|a| (lo[a]..=hi[a]).contains(&p[a]));
        frames.par_iter().zip(&q.poses).any(|(f, m)| f.pos.iter().any(|p| inside(back(m, *p))))
    };
    things.iter().filter(glass).filter(touched).map(|q| q.id).collect()
}

/// The liquids that are simulated now: since when, whose, frames done and all.
static BUSY: Mutex<Vec<(Instant, String, usize, usize)>> = Mutex::new(vec![]);

type Stop = Box<dyn Fn() -> bool>;

thread_local! {
    /// Asked after every frame of a simulation on this thread.
    static STOP: std::cell::RefCell<Option<Stop>> = const { std::cell::RefCell::new(None) };
}

/// Run `f`; a liquid that it simulates ends with an error as soon as `stop` says so.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nliquid W pour=0.01 drops=1000\n").unwrap();
/// let mut a = kiln_io::glb::Assets::new(std::env::temp_dir().join("kiln-stopped"));
/// let e = kiln_io::liquid::stoppable(|| true, || kiln_io::phys::lowered(&s, &mut a).err()).unwrap();
/// assert_eq!(e.to_string(), "liquid 'W': stopped");
/// ```
pub fn stoppable<R>(stop: impl Fn() -> bool + 'static, f: impl FnOnce() -> R) -> R {
    let old = STOP.with(|s| s.replace(Some(Box::new(stop))));
    let r = f();
    STOP.with(|s| *s.borrow_mut() = old);
    r
}

/// The liquid that is simulated now, and for how long already.
///
/// ```
/// assert!(kiln_io::liquid::simulating().is_none());
/// ```
pub fn simulating() -> Option<(std::time::Duration, String)> {
    let all = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    all.first().map(|b| (b.0.elapsed(), format!("simulating liquid {}, frame {} of {}", b.1, b.2, b.3)))
}

/// An entry of [`BUSY`] for as long as it lives.
struct Busy(Instant);

impl Busy {
    fn start(name: &str, all: usize) -> Busy {
        let t = Instant::now();
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).push((t, name.into(), 0, all));
        Busy(t)
    }

    /// Frame `f` is done; whether to stop.
    fn at(&mut self, f: usize) -> bool {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().filter(|b| b.0 == self.0).for_each(|b| b.2 = f);
        STOP.with(|s| s.borrow().as_ref().is_some_and(|s| s()))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|b| b.0 != self.0);
    }
}

/// The surface of a thing in the way. Relief that a height picture gives it near the camera is left out: a liquid lies
/// where it lies, whoever looks.
fn flat(s: &Scene, id: Id, assets: &mut Assets) -> Result<Shape, Error> {
    let mesh = |o: &Object| match &o.kind {
        ObjKind::Mesh(mi) => s.mesh(mi.mesh),
        _ => None,
    };
    let was = s.object(id).and_then(mesh).and_then(|m| m.extras.get(kiln_geo::relief::RAISED)).and_then(serde_json::Value::as_u64);
    match was.and_then(|i| s.mesh(Id(i))) {
        Some(m) => shape_of(id, m, assets),
        None => shape("liquid", s, id, assets),
    }
}

/// Simulate the liquid `x` on object `id`, or read what was simulated before.
fn simulate(s: &Scene, written: &Scene, tracks: &[Track], id: Id, x: &Liquid, assets: &mut Assets, cache: &Path) -> Result<Made, Error> {
    let gravity = written.physics.as_ref().map_or([0.0, 0.0, -9.81], |p| p.gravity);
    let places = assets.places.clone();
    let name = s.object(id).map_or("?", |o| o.name.as_str()).to_string();
    let bad = |e: String| Error::Phys(format!("liquid '{name}': {e}"));
    let (start, end) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    let count = (end - start + 1) as usize;
    let fps = s.timeline.fps.max(1.0);
    let at = |i: Id, f: usize| places.get(&i).and_then(|p| p.get(f)).copied().unwrap_or_else(|| crate::geo::world(s, tracks, i, (start + f as i32) as f32));
    let taps: Vec<math::Mat4> = if x.pour > 0.0 { (0..count).map(|f| at(id, f)).collect() } else { vec![] };
    // the vessel first
    let mut ids: Vec<Id> = x.held.into_iter().collect();
    let rest = if x.around.is_empty() { all_meshes(s, written) } else { x.around.clone() };
    ids.extend(rest.into_iter().filter(|i| *i != id && Some(*i) != x.held));
    let mut mid = taps.first().map(|m| world(m, [0.0; 3]));
    let mut room = ([0.0; 3], [0.0; 3]);
    let mut things: Vec<Thing> = vec![];
    let mut says = String::new();
    for i in ids {
        let q: Shape = flat(s, i, assets)?;
        let first = at(i, 0);
        let p: Vec<V3> = q.pos.iter().map(|p| world(&first, *p)).collect();
        let b = bounds(p.iter().copied());
        let c = *mid.get_or_insert_with(|| std::array::from_fn(|a| 0.5 * (b.0[a] + b.1[a])));
        room = (std::array::from_fn(|a| c[a] - 0.5 * x.size[a]), std::array::from_fn(|a| c[a] + 0.5 * x.size[a]));
        let poses: Vec<Pose> = (0..count).map(|f| pose(&at(i, f))).collect();
        let still = poses.iter().all(|p| *p == poses[0]);
        let size = |f: usize| -> V3 {
            let m = at(i, f);
            std::array::from_fn(|j| (0..3).map(|a| m[a][j] * m[a][j]).sum::<f64>().sqrt() as f32)
        };
        let was = size(0);
        let other = |f: usize| size(f).iter().zip(&was).any(|(v, w)| (v / w.max(1e-9) - 1.0).abs() > 0.02);
        let own = bounds(q.pos.iter().copied());
        // also a thing that grows into the box
        let meets = |f: usize| {
            let b = bounds((0..8).map(|k| world(&at(i, f), std::array::from_fn(|a| if k >> a & 1 == 1 { own.1[a] } else { own.0[a] }))));
            (0..3).all(|a| b.0[a] <= room.1[a] && b.1[a] >= room.0[a])
        };
        if (1..count).any(|f| other(f) && meets(f)) {
            says += &format!("; '{}' changes its size, the liquid meets it as large as on the first frame", s.object(i).map_or("?", |o| &o.name));
        }
        // what stands still outside the box is never met
        if still && Some(i) != x.held && x.around.is_empty() && (0..3).any(|a| b.0[a] > room.1[a] || b.1[a] < room.0[a]) {
            continue;
        }
        let own: Vec<V3> = p.iter().map(|p| back(&poses[0], *p)).collect();
        // a mirrored thing keeps its outer side outside
        let turned = {
            let c = |j: usize| [first[0][j], first[1][j], first[2][j]];
            let (a, b, c) = (c(0), c(1), c(2));
            a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0]) < 0.0
        };
        let [u, v] = if turned { [2, 1] } else { [1, 2] };
        let tris = q.tris.iter().filter_map(|t| Some([*own.get(t[0] as usize)?, *own.get(t[u] as usize)?, *own.get(t[v] as usize)?])).collect();
        if q.tris.len() > 50_000 {
            says += &format!("; '{}' has {} triangles, a simpler thing in around= is faster", s.object(i).map_or("?", |o| &o.name), q.tris.len());
        }
        things.push(Thing { id: i, tris, poses });
    }
    let mid = mid.unwrap_or([0.0; 3]);
    let room = if room.0 == room.1 { (std::array::from_fn(|a| mid[a] - 0.5 * x.size[a]), std::array::from_fn(|a| mid[a] + 0.5 * x.size[a])) } else { room };

    let mut h = Hash::default();
    h.u64(u64::from(kiln_fluid::liquid::VERSION));
    h.text(&format!("{room:?} {gravity:?} {fps} {count} {:?} {:?} {:?}", (x.held.is_some(), x.fill, x.pour, x.radius), (x.dir, x.time, x.drops), (x.thick.unwrap_or(x.what.thick()), x.what.edge())));
    for q in &things {
        h.u64(q.tris.len() as u64);
        q.tris.iter().flatten().flatten().for_each(|v| h.u64(((f64::from(*v) * 1e6).round() as i64) as u64));
        q.poses.iter().flatten().flatten().for_each(|v| h.u64(((f64::from(*v) * 1e6).round() as i64) as u64));
    }
    taps.iter().flatten().flatten().for_each(|v| h.u64(((v * 1e6).round() as i64) as u64));
    let path = cache.join(format!("liquid-{}.bin", h.hex()));
    if let Some((frames, told)) = read(&path, count) {
        let wet = wet(s, &things, &frames);
        says = told.says(x) + &says;
        return Ok(Made { frames, note: says.strip_prefix("; ").map(str::to_string), wet, path: Some(path) });
    }
    let clock = Instant::now();
    let mut busy = Busy::start(&name, count);
    let stopped = || bad("stopped".into());

    let walls = |gap: f32| -> Vec<Wall> {
        let of = |q: &Thing| {
            // the box in the thing's own space, wherever the thing goes
            let corners = q.poses.iter().flat_map(|p| (0..8).map(|i| back(p, std::array::from_fn(|a| if i >> a & 1 == 1 { room.1[a] } else { room.0[a] }))));
            Wall::new(q.tris.clone(), 2.5 * gap, bounds(corners))
        };
        things.par_iter().map(of).collect()
    };
    let first: Vec<Pose> = things.iter().map(|q| q.poses[0]).collect();
    let mut what = What { gap: 0.0, thick: x.thick.unwrap_or(x.what.thick()), gravity, lo: room.0, hi: room.1 };
    // how much there is says how large a drop is
    let mut litres = x.pour;
    if x.held.is_some() {
        let vessel = x.held.and_then(|i| s.object(i)).map_or("?", |o| &o.name);
        let world = |p: &V3| -> V3 { std::array::from_fn(|i| (0..3).map(|j| first[0][i][j] * p[j]).sum::<f32>() + first[0][i][3]) };
        let b = bounds(things[0].tris.iter().flatten().map(world));
        if (0..3).any(|a| b.0[a] < room.0[a] || b.1[a] > room.1[a]) {
            // the box lies around the middle of the vessel, or around the opening
            let need: V3 = std::array::from_fn(|a| ((2.1 * (mid[a] - b.0[a]).max(b.1[a] - mid[a])).max(x.size[a]) * 10.0 - 1e-3).ceil() / 10.0);
            return Err(bad(format!("'{vessel}' does not fit into the box size={},{},{}: size={},{},{} has room for it, more where it pours", x.size[0], x.size[1], x.size[2], need[0], need[1], need[2])));
        }
        // a coarse look is enough for most; a narrow neck is found by a finer one
        let side = {
            let b = bounds(things[0].tris.iter().flatten().copied());
            (0..3).map(|a| b.1[a] - b.0[a]).fold(0.0, f32::max)
        };
        let mut holds = 0.0;
        for parts in [48.0, 96.0, 192.0] {
            what.gap = side / parts;
            holds = Pool::new(what.clone(), walls(what.gap), first.clone()).fill(0, 0.0);
            if holds > 0.0 {
                break;
            }
        }
        if holds <= 0.0 {
            return Err(bad(format!("'{vessel}' holds nothing as it stands: it needs walls, a bottom and an open top (geo lathe with an inside); a very narrow neck can be the reason too")));
        }
        litres += holds * x.fill;
    }
    what.gap = (litres * 1e-3 / x.drops as f32).cbrt();
    let mut pool = Pool::new(what.clone(), walls(what.gap), first.clone());
    if x.held.is_some() {
        pool.fill(0, x.fill);
        let vessel = x.held.and_then(|i| s.object(i)).map_or("?", |o| &o.name);
        if pool.pos.is_empty() && x.fill > 0.0 {
            return Err(bad(format!("no drop finds its way into '{vessel}': at {:.1} mm a drop is too large for its opening; more drops= makes them smaller", what.gap * 1e3)));
        }
        for k in 0..(5.0 * REST * fps).round() as usize {
            let speed = (pool.vel.iter().flatten().map(|v| v * v).sum::<f32>() / pool.pos.len().max(1) as f32).sqrt();
            if k as f32 >= REST * fps && speed < CALM {
                break;
            }
            // a tall column would swing up and down for long
            pool.vel.iter_mut().flatten().for_each(|v| *v *= 0.5);
            pool.frame(1.0 / fps, &first, None);
            if busy.at(0) {
                return Err(stopped());
            }
        }
        pool.slowed = 0;
    }
    let before = pool.pos.len() + pool.lost;
    let on = (x.time[0] * fps).round() as usize;
    let long = (((x.time[1] - x.time[0]) * fps).round() as usize).max(1);
    // litres, opening and time say how fast it comes
    let radius = x.radius.max(0.5 * what.gap);
    let layer = std::f32::consts::PI * radius * radius * what.gap;
    if x.pour > 0.0 && x.pour * 1e-3 < layer {
        return Err(bad(format!("radius={} is too wide for pour={}: one layer of drops over that opening is already {:.2} litres; radius= is in metres (0.006 = 6 mm)", x.radius, x.pour, layer * 1e3)));
    }
    let speed = x.pour * 1e-3 / (std::f32::consts::PI * radius * radius * long as f32 / fps);
    let mut drops: Vec<(Vec<V3>, Vec<Lying>)> = Vec::with_capacity(count);
    drops.push(pool.parts());
    let mut most = pool.pos.len();
    for f in 1..count {
        let to: Vec<Pose> = things.iter().map(|q| q.poses[f]).collect();
        let tap = taps.get(f).filter(|_| (on..on + long).contains(&(f - 1))).map(|m| {
            let (a, p) = (world(m, x.dir), world(m, [0.0; 3]));
            let d: V3 = std::array::from_fn(|i| a[i] - p[i]);
            let l = d.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
            Tap { pos: p, speed: d.map(|v| v * speed / l), radius }
        });
        pool.frame(1.0 / fps, &to, tap.as_ref());
        most = most.max(pool.pos.len());
        drops.push(pool.parts());
        if busy.at(f) {
            return Err(stopped());
        }
    }
    let flowed = clock.elapsed().as_secs_f32();
    let packed: Vec<Vec<u8>> = drops
        .par_iter()
        .enumerate()
        .map(|(f, d)| {
            let poses: Vec<Pose> = things.iter().map(|q| q.poses[f]).collect();
            let mut s = skin(&d.0, what.gap, pool.walls(), &poses);
            s.join(puddles(&d.1, what.gap, x.what.edge(), pool.walls(), &poses));
            pack(&s)
        })
        .collect();
    // as it will be read the next time
    let frames = packed.iter().map(|p| unpack(&mut &p[..]).map(Arc::new)).collect::<Option<Vec<_>>>().ok_or_else(|| bad("a surface is too large: fewer drops=".into()))?;
    let secs = clock.elapsed().as_secs_f32();
    // how far a surface is from the volume of its drops
    let off = frames.par_iter().zip(&drops).filter(|(_, d)| d.0.len() + d.1.len() > 0).map(|(f, d)| (f.volume() / ((d.0.len() + d.1.len()) as f32 * what.gap.powi(3)) - 1.0).abs()).reduce(|| 0.0, f32::max);
    let lost = pool.lost as f32 / (pool.lost + pool.pos.len()).max(1) as f32;
    let wanted = x.pour * (1..count).filter(|f| (on..on + long).contains(&(f - 1))).count() as f32 / long as f32;
    let came = (pool.pos.len() + pool.lost - before) as f32 * what.gap.powi(3) * 1e3;
    let told = Told { lost, came: if wanted > 0.0 { came / wanted } else { 1.0 }, slowed: pool.slowed as u32 };
    let kept = match write(&path, &packed, told) {
        Ok(n) => format!("{:.1} MB kept until something it depends on changes", n as f64 / 1e6),
        Err(e) => format!("not kept: {e}"),
    };
    let mut note = format!("simulated in {secs:.1} s ({flowed:.1} s drops, {:.1} s surface): {most} drops of {:.1} mm, {count} frames, volume within {:.1} %, {kept}", secs - flowed, what.gap * 1e3, (100.0 * off).max(0.1));
    note += &told.says(x);
    let wet = wet(s, &things, &frames);
    Ok(Made { frames, note: Some(note + &says), wet, path: Some(path) })
}

/// Fill in the `liquid` lines of `s` in `out`, the same scene after its physics.
pub(crate) fn lower(s: &Scene, out: &mut Scene, assets: &mut Assets) -> Result<Vec<Flow>, Error> {
    let lines: Vec<(Id, Liquid)> = s.objects.iter().filter_map(|o| Some((o.id, (**o.phys.as_ref()?.liquid.as_ref()?).clone()))).collect();
    let mut all = vec![];
    if lines.is_empty() {
        return Ok(all);
    }
    let mut tracks = vec![];
    for c in &out.clips {
        tracks.extend(load::clip_tracks(out, c, assets)?.0);
    }
    let dir = crate::phys::cache_dir(&assets.base);
    // one liquid is no wall for another: all are made before the first gets its box
    let mut made = vec![];
    for (id, x) in lines {
        let m = match assets.poured.iter().find(|f| f.line == id) {
            Some(f) => Made { frames: f.frames.clone(), note: f.note.as_ref().and_then(|n| n.split_once(": ")).map(|n| n.1.to_string()), wet: f.wet.clone(), path: None },
            None => simulate(out, s, &tracks, id, &x, assets, &dir)?,
        };
        made.push((id, x, m));
    }
    let keep: Vec<PathBuf> = made.iter().filter_map(|m| m.2.path.clone()).collect();
    if !keep.is_empty() {
        tidy(&dir, &keep, LIMIT);
    }
    let mut film = None;
    let mut done: Vec<(Id, Id)> = vec![];
    for (id, x, Made { frames, note, wet, .. }) in made {
        let Some(line) = out.object(id).cloned() else { continue };
        let name = line.name.clone();
        let note = note.map(|n| format!("liquid {name}: {n}"));
        let mat = x.mat.unwrap_or_else(|| {
            let i = out.alloc_id();
            out.materials.push(look(i, &format!("{name}.liquid"), x.what));
            i
        });
        // what is hidden all the time leaves its glass alone
        let seen = line.visible || out.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == id && t.prop == Prop::Vis);
        let films: Vec<(Id, Id)> = wet.iter().copied().filter(|_| seen).filter_map(|v| Some((v, twin(out, v, &mut film, &mut done)?))).collect();
        // the box in the scene: what it takes in all frames
        let (lo, hi) = bounds(frames.iter().flat_map(|f| f.pos.iter().copied()));
        let (lo, hi) = if lo[0] > hi[0] { ([0.0; 3], [1e-4; 3]) } else { (lo, hi) };
        let mut p = PrimData::default();
        for i in 0..8 {
            p.positions.push(std::array::from_fn(|a| if i >> a & 1 == 1 { hi[a] } else { lo[a] }));
            p.normals.push([0.0, 0.0, 1.0]);
            p.uv0.push([0.0; 2]);
        }
        for q in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
            p.indices.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
        }
        let mesh = out.alloc_id();
        let src = MeshSrc::Inline(Box::new(MeshData { prims: vec![p] }));
        out.meshes.push(Mesh { id: mesh, name: format!("{name}.box"), src, mats: vec![mat], targets: vec![], extras: Default::default() });
        let object = out.alloc_id();
        let kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
        let (visible, shadow, camera) = (line.visible, line.shadow, line.camera);
        out.objects.push(Object { kind, visible, shadow, camera, shadow_catcher: line.shadow_catcher, holdout: line.holdout, ..Object::new(object, &free(out, &format!("{name}.surface"))) });
        // a lamp for the object of the line, or for what it hangs on, is one for its surface
        let up: Vec<Id> = std::iter::successors(Some(id), |i| out.object(*i).and_then(|o| o.parent)).take(64).collect();
        for o in &mut out.objects {
            if let ObjKind::Light(l) = &mut o.kind {
                if l.only.iter().any(|i| up.contains(i)) {
                    l.only.push(object);
                }
            }
        }
        // shown and hidden with the line's object
        for c in &mut out.clips {
            let seen: Vec<Track> = c.tracks.iter().filter(|t| t.target == id && t.prop == Prop::Vis).cloned().collect();
            c.tracks.extend(seen.into_iter().map(|t| Track { target: object, ..t }));
        }
        if let Some(o) = out.object_mut(id) {
            o.phys = None;
        }
        let flags = std::iter::once(object).chain(films.iter().map(|f| f.1)).filter_map(|i| out.object(i));
        let flags = flags.map(|o| (o.name.clone(), [o.shadow, o.camera, o.shadow_catcher, o.holdout])).collect();
        all.push(Flow { object, line: id, name, start: s.timeline.start, frames, note, films, flags, wet });
    }
    Ok(all)
}

/// `name`, or with a number when the scene has an object of that name: hidden things and light lists go by name.
fn free(s: &Scene, name: &str) -> String {
    let has = |n: &str| s.objects.iter().any(|o| o.name == n);
    std::iter::once(name.to_string()).chain((2..).map(|k| format!("{name}{k}"))).find(|n| !has(n)).unwrap_or_default()
}

/// The film that stands for the glass `v`, on the same place: one for all liquids, of one material.
fn twin(out: &mut Scene, v: Id, film: &mut Option<Id>, done: &mut Vec<(Id, Id)>) -> Option<Id> {
    if let Some(d) = done.iter().find(|d| d.0 == v) {
        return Some(d.1);
    }
    let o = out.object(v)?.clone();
    let ObjKind::Mesh(mi) = &o.kind else { return None };
    let mut mesh = out.mesh(mi.mesh)?.clone();
    let mat = *film.get_or_insert_with(|| {
        let mut m = Material::new(out.alloc_id(), &format!("liquid{FILM}"));
        m.base = [1.0, 1.0, 1.0, GIVES_BACK];
        (m.metal, m.rough, m.alpha, m.clear_shadow) = (1.0, 0.0, AlphaMode::Blend, true);
        out.materials.push(m);
        out.materials[out.materials.len() - 1].id
    });
    mesh.id = out.alloc_id();
    mesh.name += FILM;
    mesh.mats = vec![mat; mats(out, &o).len()];
    let id = out.alloc_id();
    let kind = ObjKind::Mesh(MeshInst { mesh: mesh.id, outline: None, ..mi.clone() });
    out.meshes.push(mesh);
    let (shadow, camera) = (o.shadow, o.camera);
    let name = free(out, &format!("{}{FILM}", o.name));
    out.objects.push(Object { kind, shadow, camera, shadow_catcher: o.shadow_catcher, holdout: o.holdout, ..Object::new(id, &name) });
    out.object_mut(id)?.parent = Some(v);
    done.push((v, id));
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_fluid::wall::STILL;

    const GLASS: &str = "kiln 1\nscene s\ntimeline fps=24 frames=1..30\nmesh m cube size=0.1\nobj Floor mesh=m pos=0,0,-0.05\n";

    #[test]
    fn a_line_becomes_a_surface_and_is_kept() {
        let s = kiln_lang::parse(&format!("{GLASS}liquid Milk pos=0,0,0.05 what=milk pour=0.02 time=0,0.5 radius=0.004 drops=1000\n")).unwrap();
        let dir = std::env::temp_dir().join(format!("kiln-liquid-{}", std::process::id()));
        let mut a = Assets::new(&dir);
        let run = |a: &mut Assets| {
            let (low, _) = crate::phys::lowered_all(&s, a).unwrap();
            (low.into_owned(), std::mem::take(&mut a.liquid))
        };
        let (low, all) = run(&mut a);
        let g = &all[0];
        assert!(all.len() == 1 && g.frames.len() == 30 && g.at(1.0).quads.is_empty());
        let v = g.at(13.0).volume() * 1000.0;
        assert!((v / 0.02 - 1.0).abs() < 0.05, "{v} litres after all was poured");
        assert!(!low.has_phys() && matches!(low.object(g.object).unwrap().kind, ObjKind::Mesh(_)));
        assert!(low.materials.iter().any(|m| m.name == "Milk.liquid" && m.transmission == 0.0));
        let note = g.note.clone().unwrap();
        assert!(note.contains(" s (") && note.contains(" MB kept") && note.contains("volume within "), "{note}");
        // from the disk the second time, the same; most of it fell off the small floor, which is said again
        let again = run(&mut a).1;
        assert!(again[0].frames == g.frames);
        let note = again[0].note.clone().unwrap();
        assert!(note.contains("ran out of its box") && !note.contains("simulated"), "{note}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clear_glass_around_a_liquid_gets_a_film() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-film-{}", std::process::id()));
        let run = |what: &str, glass: &str| {
            let t = format!("{GLASS}mat G transmission=1 {glass}\nobj Cup mat=G\ngeo Cup lathe path=\"0,0 0.03,0 0.03,0.05 0.027,0.05 0.027,0.004 0,0.004\" as=poly sides=16\nobj Far mat=G mesh=m pos=0.3,0,0\nliquid W pos=0,0,0.06 what={what} pour=0.02 time=0,0.5 radius=0.004 drops=1000\n");
            let mut a = Assets::new(&dir);
            let s = kiln_lang::parse(&t).unwrap();
            let shaped = crate::geo::lowered(&s, &mut a).0;
            let (low, _) = crate::phys::lowered_all(&shaped, &mut a).unwrap();
            (low.into_owned(), std::mem::take(&mut a.liquid))
        };
        let (mut low, all) = run("water", "rough=0");
        assert_eq!(all[0].films.len(), 1);
        let (cup, film) = all[0].films[0];
        let o = low.object(film).unwrap();
        assert!(low.object(cup).unwrap().name == "Cup" && o.name == "Cup.film" && o.parent == Some(cup) && o.visible);
        let ObjKind::Mesh(mi) = &o.kind else { panic!() };
        assert!(mats(&low, o).iter().all(|m| low.material(*m).unwrap().alpha == AlphaMode::Blend) && low.mesh(mi.mesh).is_some());
        hide(&all, &mut low);
        assert!(!low.object(film).unwrap().visible && low.object(cup).unwrap().visible);
        assert_eq!(run("milk", "rough=0").1[0].films.len(), 1, "fast does not see milk through real glass either");
        for (what, glass) in [("milk", "rough=0.4"), ("water", "rough=0.4"), ("water", "rough=0 base=0.2,0.6,0.3")] {
            assert!(run(what, glass).1[0].films.is_empty(), "{what} in {glass}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn low(text: &str, a: &mut Assets) -> Result<(Scene, Vec<Flow>), Error> {
        let s = kiln_lang::parse(text).unwrap();
        let shaped = crate::geo::lowered(&s, a).0;
        let (low, _) = crate::phys::lowered_all(&shaped, a)?;
        Ok((low.into_owned(), std::mem::take(&mut a.liquid)))
    }
    const CUP: &str = "geo Cup lathe path=\"0,0 0.03,0 0.03,0.05 0.027,0.05 0.027,0.004 0,0.004\" as=poly sides=16\n";

    /// What a bone does with the vessel comes from outside; posed for one frame, the scene gets what was poured.
    #[test]
    fn a_vessel_goes_where_the_places_say() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-places-{}", std::process::id()));
        let mut a = Assets::new(&dir);
        let t = format!("kiln 1\nscene s\ntimeline fps=24 frames=0..20\nobj Cup pos=0,0,1\n{CUP}liquid W in=Cup what=milk fill=0.5 drops=1000\n");
        let cup = kiln_lang::parse(&t).unwrap().find(kiln_ir::Kind::Object, "Cup").unwrap();
        let turn = |f: i32| math::trs_to_mat4([0.0, 0.0, 1.0], math::euler_to_quat([f64::from(f) * 0.15, 0.0, 0.0]), [1.0; 3]);
        a.places = Arc::new([(cup, (0..21).map(turn).collect())].into());
        let flow = low(&t, &mut a).unwrap().1;
        let least = |f: &Flow| f.frames[20].pos.iter().map(|p| p[2]).fold(f32::MAX, f32::min);
        assert!(least(&flow[0]) < 0.9, "it stays in: {}", least(&flow[0]));
        // the same lines, posed: no other simulation although the cup is somewhere else
        a.places = Default::default();
        a.poured = flow.clone();
        let again = low(&t.replace("pos=0,0,1", "pos=0,0.2,1"), &mut a).unwrap().1;
        assert!(Arc::ptr_eq(&again[0].frames[20], &flow[0].frames[20]) && again[0].note == flow[0].note);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_line_keeps_its_place_and_children() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-own-{}", std::process::id()));
        let t = format!("{GLASS}obj Hand pos=1,0,0\nliquid W pos=0,0,0.05 what=milk pour=0.02 time=0,0.5 radius=0.004 drops=1000\nobj Kid parent=W mesh=m pos=0,0,0.3\nset W.parent=Hand W.shadow=off\n");
        let t = if kiln_lang::parse(&t).is_ok() { t } else { t.replace("set W.parent=Hand W.shadow=off\n", "") };
        let (s, all) = low(&t, &mut Assets::new(&dir)).unwrap();
        let at = |i: Id| s.world_matrices()[&i].map(|r| r[3]);
        let own = |n: &str| s.find(kiln_ir::Kind::Object, n).unwrap();
        assert!((at(own("Kid"))[2] - 0.35).abs() < 1e-6 && all[0].line == own("W") && all[0].object == own("W.surface"));
        let o = s.object(all[0].object).unwrap();
        assert!(o.parent.is_none() && o.xf == Default::default() && matches!(o.kind, ObjKind::Mesh(_)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_solid_things_of_the_scene_are_walls() {
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=1..5\nmesh m cube size=0.1\nmat Fog volume=1\nobj Floor mesh=m\nobj Mist mesh=m mat=Fog\nobj Ball mesh=m pos=3,0,0\nparticles Rain burst=1:5 inst=Ball\nliquid W pour=0.1\n";
        let s = kiln_lang::parse(t).unwrap();
        let mut a = Assets::new(std::env::temp_dir());
        let out = crate::phys::bake(&s, &mut a, crate::phys::Cache::Use).unwrap().scene;
        let names: Vec<_> = all_meshes(&out, &s).iter().map(|i| out.object(*i).unwrap().name.clone()).collect();
        assert_eq!(names, ["Floor", "Ball"]);
    }

    #[test]
    fn what_cannot_be_poured_says_why() {
        let e = |more: &str, line: &str| {
            let t =
                format!("kiln 1\nscene s\ntimeline fps=24 frames=0..3\nobj Cup\n{more}\n{line}\n");
            low(&t, &mut Assets::new(std::env::temp_dir()))
                .expect_err(line)
                .to_string()
        };
        // a bottle whose neck is narrower than one of its thousand drops
        let neck = "geo Cup lathe path=\"0,0 0.05,0 0.05,0.1 0.006,0.11 0.006,0.13 0.004,0.13 0.004,0.108 0.047,0.098 0.047,0.004 0,0.004\" as=poly sides=24";
        let t = e(neck, "liquid W in=Cup drops=1000");
        assert!(t.contains("no drop finds its way into 'Cup'") && t.contains("more drops="), "{t}");
        let t = e(CUP, "liquid W in=Cup size=0.1,0.04,0.1");
        assert!(t.contains("does not fit into the box size=0.1,0.04,0.1: size=0.1,0.1,0.1 has room"), "{t}");
        let t = e(CUP, "liquid W pour=0.05 radius=0.5");
        assert!(t.contains("radius=0.5 is too wide for pour=0.05"), "{t}");
    }

    #[test]
    fn what_ran_out_of_the_box_is_said_every_time() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-lost-{}", std::process::id()));
        let mut a = Assets::new(&dir);
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=1..20\nliquid W pour=0.02 time=0,0.2 drops=1000 size=0.2,0.2,0.2\n";
        for _ in 0..2 {
            let n = low(t, &mut a).unwrap().1[0].note.clone().unwrap_or_default();
            assert!(n.contains("% ran out of its box (size=)"), "{n}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn note(t: &str, a: &mut Assets) -> String {
        low(t, a).unwrap().1[0].note.clone().unwrap_or_default()
    }

    fn fresh(name: &str) -> (PathBuf, Assets) {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Assets::new(dir))
    }

    /// A body that hangs on bones by `armature=` would stand there in its rest shape.
    #[test]
    fn a_rigged_body_is_no_wall() {
        let t = "kiln 1\nscene s\nmesh m cube size=0.1\nobj Rig\nbone Rig.b head=0,0,0 tail=0,0,1\nobj Body mesh=m armature=Rig parent=Rig\nobj Floor mesh=m\nliquid W pour=0.1\n";
        let s = kiln_lang::parse(t).unwrap();
        let names: Vec<_> = all_meshes(&s, &s).iter().map(|i| s.object(*i).unwrap().name.clone()).collect();
        assert_eq!(names, ["Floor"]);
    }

    /// The same thickness, another edge: not the puddles of the liquid before.
    #[test]
    fn another_liquid_is_another_simulation() {
        let (dir, mut a) = fresh("edge");
        let t = |what: &str| format!("{GLASS}liquid W pos=0,0,0.05 what={what} thick=1e-6 pour=0.004 time=0,0.1 radius=0.004 drops=1000\n");
        let (oil, honey) = (low(&t("oil"), &mut a).unwrap().1, low(&t("honey"), &mut a).unwrap().1);
        assert!(oil[0].frames != honey[0].frames);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A thing that grows where it stands, along one axis, or into the box is named; one that stays small elsewhere is not.
    #[test]
    fn what_changes_its_size_is_said() {
        for (keys, said) in [
            ("obj P mesh=m pos=0,0,-0.1\nclip A\ntrack A P.scale linear 0:0.004,0.004,0.0002 4:0.4,0.4,0.02", true),
            ("obj P mesh=m pos=0,0,-0.1\nclip A\ntrack A P.scale linear 0:1,1,0.02 4:1,1,0.5", true),
            ("obj P mesh=m pos=1,0,0 scale=0.1\nclip A\ntrack A P.scale linear 0:0.1,0.1,0.1 4:20,20,20", true),
            ("obj P mesh=m pos=5,0,0\nclip A\ntrack A P.scale linear 0:0.1,0.1,0.1 4:2,2,2", false),
            ("obj P mesh=m pos=0,0,-0.1", false),
        ] {
            let (dir, mut a) = fresh("size");
            let t = format!("kiln 1\nscene s\ntimeline fps=24 frames=0..5\nmesh m cube size=0.1\n{keys}\nliquid W pour=0.002 time=0,0.1 drops=1000 size=1,1,1\n");
            for _ in 0..2 {
                let n = note(&t, &mut a);
                assert_eq!(n.contains("'P' changes its size"), said, "{keys}: {n}");
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The size a refusal asks for is enough, wherever the opening is.
    #[test]
    fn the_size_it_asks_for_is_enough() {
        let (dir, mut a) = fresh("room");
        let t = |size: &str| format!("kiln 1\nscene s\ntimeline fps=24 frames=0..1\nobj Tub\ngeo Tub lathe path=\"0,0 0.7,0 0.7,0.5 0.66,0.5 0.66,0.05 0,0.05\" as=poly sides=24\nobj W pos=0.6,0,0.6\nliquid W in=Tub fill=0.1 pour=0.5 drops=1000 {size}\n");
        let e = low(&t(""), &mut a).err().unwrap().to_string();
        let size = e.rsplit("size=").next().unwrap().split(' ').next().unwrap().to_string();
        assert!(e.contains("does not fit") && low(&t(&format!("size={size}")), &mut a).is_ok(), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A flask with a neck narrower than two cells of the first look.
    #[test]
    fn a_narrow_neck_is_found() {
        let (dir, mut a) = fresh("neck");
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=0..0\nobj F\ngeo F lathe path=\"0,0 0.053,0 0.053,0.18 0.0065,0.24 0.0065,0.3 0.005,0.3 0.005,0.24 0.05,0.18 0.05,0.004 0,0.004\" as=poly sides=48\nliquid W in=F fill=0.02 drops=1000\n";
        assert!(low(t, &mut a).unwrap().1[0].at(0.0).volume() > 1e-5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Held back drops and an opening that gives another amount are told by the run and by the file it kept.
    #[test]
    fn what_went_wrong_is_said_every_time() {
        for (line, says) in [("pour=0.0002 radius=0.001 drops=1000", "wanted to go faster"), ("pos=0,0,0.6 pour=0.2 radius=0.0866 time=0,0.4 drops=1000", "litres came out for pour=0.2")] {
            let (dir, mut a) = fresh("said");
            let t = format!("kiln 1\nscene s\ntimeline fps=24 frames=0..12\nliquid W {line}\n");
            for _ in 0..2 {
                let n = note(&t, &mut a);
                assert!(n.contains(says), "{line}: {n}");
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let (dir, mut a) = fresh("right");
        let n = note("kiln 1\nscene s\ntimeline fps=24 frames=0..12\nliquid W pour=0.02 time=0,1 drops=1000\n", &mut a);
        assert!(!n.contains("litres came out"), "{n}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Lamps for the line's object or its parent light the surface, its flags are the line's, its name is its own, and
    /// keys on it are no mistake.
    #[test]
    fn the_surface_is_treated_as_the_line_says() {
        let (dir, mut a) = fresh("flags");
        let t = format!("{GLASS}mat G transmission=1 rough=0\nobj Tray\nobj Cup mat=G camera=off\n{CUP}obj W parent=Tray holdout=on\nobj W.surface\nliquid W in=Cup fill=0.5 drops=1000\nlight A area power=5 only=W\nlight B area power=5 only=Tray\nlight C area power=5 only=Floor\nclip V\ntrack V W.vis 0:1 3:0\n");
        let s = kiln_lang::parse(&t).unwrap();
        assert!(kiln_ir::keys::idle(&s).is_empty(), "{:?}", kiln_ir::keys::idle(&s));
        let (s, all) = low(&t, &mut a).unwrap();
        let lit = s.lit_only();
        assert_eq!(lit.iter().map(|l| l.1.contains(&all[0].object)).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(all[0].flags, [("W.surface2".to_string(), [true, true, false, true]), ("Cup.film".to_string(), [true, false, false, false])]);
        // hidden all the time: its glass stays glass
        assert!(low(&t.replace("holdout=on", "hide=on").replace("clip V\ntrack V W.vis 0:1 3:0\n", ""), &mut a).unwrap().1[0].films.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A shot of a thing is the same with milk poured between it and the camera (clear water never blocks a view).
    #[test]
    fn a_shot_does_not_go_round_its_box() {
        let (dir, mut a) = fresh("shot");
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=0..6\nmesh m cube size=1\nobj Table mesh=m pos=0,0,-0.02 scale=1.1,0.7,0.04\nobj Lemon mesh=m pos=0.05,0.13,0.02 scale=0.04\ncam C shot=closeup of=Lemon\n";
        let eye = |s: &Scene| s.world_matrices()[&s.find(kiln_ir::Kind::Object, "C").unwrap()];
        let dry = eye(&crate::phys::lowered(&kiln_lang::parse(t).unwrap(), &mut a).unwrap());
        let p: [f64; 3] = std::array::from_fn(|i| 0.5 * (dry[i][3] + [0.05, 0.13, 0.02][i]));
        let wet = format!("{t}liquid W pos={:.3},{:.3},{:.3} what=milk pour=0.1 radius=0.03 time=0,0.2 drops=1000 size=0.5,0.5,0.5\n", p[0], p[1], p[2] + 0.03);
        let (s, all) = low(&wet, &mut a).unwrap();
        assert_eq!(eye(&s), dry);
        assert!(s.object(all[0].object).unwrap().visible);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Relief that is made for one camera does not count: the liquid meets the mesh it was made of.
    #[test]
    fn relief_near_the_camera_does_not_count() {
        let (dir, mut a) = fresh("relief");
        let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube size=0.1\nobj Floor mesh=m\nliquid W pour=0.1\n").unwrap();
        let id = s.find(kiln_ir::Kind::Object, "Floor").unwrap();
        let before = flat(&s, id, &mut a).unwrap().pos;
        let mut up = s.meshes[0].clone();
        up.extras.insert(kiln_geo::relief::RAISED.into(), up.id.0.into());
        up.id = s.alloc_id();
        up.src = MeshSrc::Inline(Default::default());
        if let ObjKind::Mesh(mi) = &mut s.object_mut(id).unwrap().kind {
            mi.mesh = up.id;
        }
        s.meshes.push(up);
        assert!(before.len() >= 8 && flat(&s, id, &mut a).unwrap().pos == before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tall glass is at rest when the film begins. It stands a tenth lower than it should: the drops give way under so
    /// much weight (docs/LIQUID.md, Limits).
    #[test]
    fn a_tall_glass_stands_still_from_the_start() {
        let (dir, mut a) = fresh("tall");
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=0..12\nobj G\ngeo G lathe path=\"0,0 0.053,0 0.053,0.3 0.05,0.3 0.05,0.004 0,0.004\" as=poly sides=32\nliquid W in=G fill=0.7 drops=5000\n";
        let f = &low(t, &mut a).unwrap().1[0];
        // the middle of the surface, seen from above
        let high = |k: usize| f.frames[k].pos.iter().filter(|p| p[0].hypot(p[1]) < 0.035).map(|p| p[2]).fold(0.0, f32::max);
        let right = 0.004 + 0.7 * 0.296;
        let all: Vec<f32> = [0, 3, 6, 12].into_iter().map(high).collect();
        println!("{all:?}, right is {right}");
        assert!(all.iter().all(|h| (0.87..1.02).contains(&(h / right)) && (h - all[0]).abs() < 0.001), "{all:?}, right is {right}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While it simulates that can be asked, and told to stop it ends within a frame.
    #[test]
    fn it_can_be_stopped_and_says_how_far_it_is() {
        let (dir, mut a) = fresh("stop");
        let seen = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let see = seen.clone();
        let stop = move || {
            see.borrow_mut().extend(simulating().map(|s| s.1));
            see.borrow().len() >= 3
        };
        let e = stoppable(stop, || low("kiln 1\nscene s\ntimeline fps=24 frames=0..90\nliquid Slow pour=0.02 drops=1000\n", &mut a).err()).unwrap();
        assert!(e.to_string().contains("stopped") && seen.borrow().len() == 3, "{e} {seen:?}");
        assert!(!dir.join(".kiln-cache/phys").exists());
    }

    /// No file takes a liquid: it is named and left out, and no simulation can stop the export.
    #[test]
    fn files_get_no_liquid() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = kiln_lang::parse(&format!("{GLASS}obj Cup\n{CUP}liquid W in=Cup\n")).unwrap();
        let e = crate::export::export_glb(&s, &mut Assets::new(&dir), &dir.join("a.glb")).unwrap();
        assert!(e.dropped.iter().any(|d| d == "liquid 'W': glTF has no liquid"), "{:?}", e.dropped);
        let s = kiln_lang::parse(&format!("{GLASS}liquid W in=Floor\n")).unwrap();
        crate::convert::export_mesh(&s, &mut Assets::new(&dir), &dir.join("a.obj")).unwrap();
        let t = std::fs::read_to_string(dir.join("a.obj")).unwrap();
        assert!(t.contains("Floor") && t.lines().filter(|l| l.starts_with("v ")).count() <= 24, "{t}");
        assert!(!dir.join(".kiln-cache/phys").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_vessel_without_an_inside_says_so() {
        let s = kiln_lang::parse(&format!("{GLASS}liquid W in=Floor\n")).unwrap();
        let e = crate::phys::lowered_all(&s, &mut Assets::new(std::env::temp_dir())).err().unwrap().to_string();
        assert!(e.contains("'Floor' holds nothing"), "{e}");
    }

    #[test]
    fn the_oldest_go_when_the_room_is_used_up() {
        let dir = std::env::temp_dir().join(format!("kiln-liquid-tidy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |n: &str, age: u64| {
            let p = dir.join(n);
            std::fs::write(&p, [0u8; 100]).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
            p
        };
        let all = [file("liquid-a.bin", 30), file("liquid-b.bin", 20), file("liquid-c.bin", 10), file("gas-d.bin", 99)];
        let half = file("liquid-e.tmp7", 40);
        tidy(&dir, &all[2..3], 200);
        assert_eq!(all.each_ref().map(|p| p.exists()), [false, true, true, true]);
        assert!(!half.exists());
        tidy(&dir, &all[2..3], 10);
        assert_eq!(all.each_ref().map(|p| p.exists()), [false, false, true, true]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pose_has_no_scale() {
        let m: math::Mat4 = [[0.0, -2.0, 0.0, 1.0], [2.0, 0.0, 0.0, 2.0], [0.0, 0.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0]];
        let p = pose(&m);
        assert_eq!(p, [[0.0, -1.0, 0.0, 1.0], [1.0, 0.0, 0.0, 2.0], [0.0, 0.0, 1.0, 3.0]]);
        assert_eq!(back(&p, world(&m, [1.0, 2.0, 3.0])), [2.0, 4.0, 6.0]);
        assert_eq!(pose(&math::IDENTITY), STILL);
    }
}
