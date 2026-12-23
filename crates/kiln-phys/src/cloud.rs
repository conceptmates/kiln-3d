//! Baked particles: one block of columns per frame, on disk or in memory, read when a frame is drawn. [`Cloud::quads`]
//! turns dots, cards, streaks and trails into camera-facing quads and [`Cloud::instances`] places mesh copies; every
//! renderer (fast, pt, Blender) draws from these two, so they show the same particles.
use kiln_ir::math;
use kiln_ir::noise::rand;
use kiln_ir::particles::*;
use kiln_ir::Id;
use rayon::prelude::*;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAGIC: &[u8; 8] = b"KILNPRT1";
/// Largest bake of one system.
pub const MAX_BYTES: u64 = 6 << 30;
/// Longest trail, in quads.
const MAX_SEGS: usize = 64;
/// Quads of a trail per frame of motion.
const SEGS_PER_FRAME: usize = 3;

/// Linear RGB as shared-exponent `RGB9E5`.
///
/// ```
/// use kiln_phys::cloud::{pack_rgb, unpack_rgb};
/// let c = unpack_rgb(pack_rgb([4.0, 0.5, 0.0]));
/// assert!((c[0] - 4.0).abs() < 0.01 && (c[1] - 0.5).abs() < 0.01 && c[2] == 0.0);
/// assert_eq!(unpack_rgb(pack_rgb([1.0; 3])), [1.0; 3]);
/// ```
pub fn pack_rgb(c: [f32; 3]) -> u32 {
    let c = c.map(|v| if v > 0.0 { v.min(65408.0) } else { 0.0 });
    let m = c[0].max(c[1]).max(c[2]);
    if m <= 0.0 {
        return 0;
    }
    let mut e = (m.log2().floor() as i32).max(-16) + 16;
    let mut d = 2f32.powi(e - 24);
    if (m / d).round() >= 512.0 {
        e += 1;
        d *= 2.0;
    }
    let q = c.map(|v| (v / d).round() as u32);
    q[0] | q[1] << 9 | q[2] << 18 | (e as u32) << 27
}

pub fn unpack_rgb(v: u32) -> [f32; 3] {
    let d = 2f32.powi((v >> 27) as i32 - 24);
    [v & 511, v >> 9 & 511, v >> 18 & 511].map(|x| x as f32 * d)
}

/// Opacity (16 bit) and glow (half float).
///
/// ```
/// use kiln_phys::cloud::{pack_look, unpack_look};
/// assert_eq!(unpack_look(pack_look(1.0, 20.0)), [1.0, 20.0]);
/// ```
pub fn pack_look(opacity: f32, glow: f32) -> u32 {
    let o = (opacity.clamp(0.0, 1.0) * 65535.0).round() as u32;
    o | (half::f16::from_f32(glow.clamp(0.0, 65000.0)).to_bits() as u32) << 16
}

pub fn unpack_look(v: u32) -> [f32; 2] {
    [
        (v & 65535) as f32 / 65535.0,
        half::f16::from_bits((v >> 16) as u16).to_f32(),
    ]
}

/// Which optional columns a system's drawing needs.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub vel: bool,
    pub turn: bool,
    pub cell: bool,
    pub lay: bool,
}

impl Look {
    pub fn of(p: &Particles) -> Look {
        Look {
            vel: matches!(p.draw, Draw::Streak | Draw::Trail) || p.align == Align::Vel,
            turn: matches!(p.draw, Draw::Card | Draw::Inst),
            cell: p.flip.is_some(),
            lay: p.draw == Draw::Inst && p.hit != OnHit::None,
        }
    }
}

/// One frame of a system, in birth order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameOut {
    pub id: Vec<u32>,
    pub pos: [Vec<f32>; 3],
    pub vel: Option<[Vec<f32>; 3]>,
    pub turn: Option<Vec<f32>>,
    /// Copies that touch something: [`pack_lay`].
    pub lay: Option<Vec<u32>>,
    pub size: Vec<f32>,
    pub cell: Vec<f32>,
    pub rgb: Vec<u32>,
    pub look: Vec<u32>,
}

impl FrameOut {
    pub fn len(&self) -> usize {
        self.id.len()
    }
    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }
    /// `[tag, bytes...]` per column: 0 = none, 1 = one value for all, 2 = one per particle.
    fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(self.len() * 32 + 64);
        let mut put = |v: &[u32]| {
            if v.is_empty() {
                b.push(0);
            } else if v.iter().all(|x| *x == v[0]) {
                b.push(1);
                b.extend(v[0].to_le_bytes());
            } else {
                b.push(2);
                v.iter().for_each(|x| b.extend(x.to_le_bytes()));
            }
        };
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        put(&self.id);
        self.pos.iter().for_each(|c| put(&bits(c)));
        match &self.vel {
            Some(v) => v.iter().for_each(|c| put(&bits(c))),
            None => (0..3).for_each(|_| put(&[])),
        }
        put(&bits(self.turn.as_deref().unwrap_or(&[])));
        put(self.lay.as_deref().unwrap_or(&[]));
        put(&bits(&self.size));
        put(&bits(&self.cell));
        put(&self.rgb);
        put(&self.look);
        b
    }
    fn decode(b: &[u8], n: usize) -> Option<FrameOut> {
        // where each column is, then all of them at once
        let mut at = 0;
        let mut cols: Vec<(u8, &[u8])> = Vec::with_capacity(13);
        for _ in 0..13 {
            let tag = *b.get(at)?;
            at += 1;
            let len = [0, 4].get(tag as usize).copied().unwrap_or(4 * n);
            cols.push((tag, b.get(at..at + len)?));
            at += len;
        }
        let words = |(tag, raw): &(u8, &[u8])| -> Vec<u32> {
            let c = raw.as_chunks::<4>().0;
            match tag {
                0 => vec![],
                1 => vec![u32::from_le_bytes(c[0]); n],
                _ => c
                    .par_iter()
                    .with_min_len(1 << 16)
                    .map(|c| u32::from_le_bytes(*c))
                    .collect(),
            }
        };
        let mut all = cols.par_iter().map(words).collect::<Vec<_>>().into_iter();
        let mut get = || all.next();
        let f = |v: Vec<u32>| v.into_iter().map(f32::from_bits).collect::<Vec<_>>();
        let id = get()?;
        let pos = [f(get()?), f(get()?), f(get()?)];
        let vel = [f(get()?), f(get()?), f(get()?)];
        let turn = f(get()?);
        let lay = get()?;
        let o = FrameOut {
            id,
            pos,
            vel: (!vel[0].is_empty()).then_some(vel),
            turn: (!turn.is_empty()).then_some(turn),
            lay: (!lay.is_empty()).then_some(lay),
            size: f(get()?),
            cell: f(get()?),
            rgb: get()?,
            look: get()?,
        };
        (o.id.len() == n).then_some(o)
    }
}

/// 64-bit check of a block, word by word.
fn sum(b: &[u8]) -> u64 {
    let (w, r) = b.as_chunks::<8>();
    let mix = |h: u64, x: u64| (h ^ x).wrapping_mul(0x9E3779B97F4A7C15).rotate_left(29);
    let h = w
        .iter()
        .fold(b.len() as u64, |h, c| mix(h, u64::from_le_bytes(*c)));
    r.iter().fold(h, |h, x| mix(h, *x as u64))
}

/// Offset, length, particles and check of one frame's block.
type Entry = [u64; 4];

/// Takes a system's frames in order.
pub struct Sink {
    file: Option<(File, PathBuf, PathBuf)>,
    mem: Vec<u8>,
    at: u64,
    index: Vec<Entry>,
}

impl Sink {
    /// To `path` (written beside it and renamed at the end), or to memory.
    pub fn new(path: Option<&Path>) -> std::io::Result<Sink> {
        let file = match path {
            Some(p) => {
                std::fs::create_dir_all(p.parent().unwrap_or(Path::new(".")))?;
                let tmp = p.with_extension(format!("tmp{}", std::process::id()));
                let mut f = File::create(&tmp)?;
                f.write_all(MAGIC)?;
                Some((f, tmp, p.to_path_buf()))
            }
            None => None,
        };
        Ok(Sink {
            file,
            mem: vec![],
            at: MAGIC.len() as u64,
            index: vec![],
        })
    }

    pub fn frame(&mut self, f: &FrameOut) -> Result<(), String> {
        let b = f.encode();
        if self.at + b.len() as u64 > MAX_BYTES {
            return Err(format!(
                "the bake grows past {} GB ({} particles alive)",
                MAX_BYTES >> 30,
                f.len()
            ));
        }
        self.index
            .push([self.at, b.len() as u64, f.len() as u64, sum(&b)]);
        self.at += b.len() as u64;
        match &mut self.file {
            Some((f, ..)) => f
                .write_all(&b)
                .map_err(|e| format!("cannot write the bake: {e}")),
            None => {
                self.mem.extend(b);
                Ok(())
            }
        }
    }

    /// Add the report and close.
    pub fn done(mut self, report: &[u8]) -> std::io::Result<Data> {
        let mut t = vec![];
        self.index
            .iter()
            .flatten()
            .for_each(|v| t.extend(v.to_le_bytes()));
        t.extend(report);
        let tail = [self.index.len() as u64, report.len() as u64, sum(&t)];
        tail.iter().for_each(|v| t.extend(v.to_le_bytes()));
        t.extend(MAGIC);
        let index = std::mem::take(&mut self.index);
        match self.file.take() {
            Some((mut f, tmp, path)) => {
                f.write_all(&t)?;
                drop(f);
                std::fs::rename(&tmp, &path)?;
                Ok(Data::new(index, Store::File(Mutex::new(File::open(&path)?))))
            }
            None => Ok(Data::new(
                index,
                Store::Mem(std::mem::take(&mut self.mem)),
            )),
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Some((_, tmp, _)) = &self.file {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

#[derive(Debug)]
enum Store {
    Mem(Vec<u8>),
    File(Mutex<File>),
}

/// The frames of a baked system.
#[derive(Debug)]
pub struct Data {
    index: Vec<Entry>,
    store: Store,
    /// Frames whose check was right once.
    good: Vec<AtomicBool>,
    /// The frames read last: neighbours are asked for again and again.
    last: Mutex<Vec<(usize, Arc<FrameOut>)>>,
}

/// Frames kept in memory.
const HOLD: usize = 4;

/// Fill `v` from `at` on, many parts at once where the system can.
fn read_at(f: &mut File, at: u64, v: &mut [u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        let (f, part) = (&*f, 1 << 21);
        v.par_chunks_mut(part)
            .enumerate()
            .try_for_each(|(i, c)| f.read_exact_at(c, at + (i * part) as u64))
    }
    #[cfg(not(unix))]
    {
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(v)
    }
}

impl Data {
    fn new(index: Vec<Entry>, store: Store) -> Data {
        Data {
            good: index.iter().map(|_| AtomicBool::new(false)).collect(),
            index,
            store,
            last: Mutex::default(),
        }
    }
    /// Open a bake; `None` when it is missing or damaged. Also returns the report's bytes.
    pub fn open(path: &Path) -> Option<(Data, Vec<u8>)> {
        let mut f = File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.checked_sub(32)?)).ok()?;
        let mut t = [0u8; 32];
        f.read_exact(&mut t).ok()?;
        let w: [u64; 3] = std::array::from_fn(|i| u64::from_le_bytes(t.as_chunks::<8>().0[i]));
        if &t[24..] != MAGIC || w[0] > len / 32 || w[1] > len {
            return None;
        }
        let n = w[0] * 32 + w[1];
        f.seek(SeekFrom::Start(len.checked_sub(32 + n)?)).ok()?;
        let mut b = vec![0u8; n as usize];
        f.read_exact(&mut b).ok()?;
        if sum(&b) != w[2] {
            return None;
        }
        let (ix, rep) = b.split_at(w[0] as usize * 32);
        let index = ix
            .as_chunks::<32>()
            .0
            .iter()
            .map(|c| std::array::from_fn(|i| u64::from_le_bytes(c.as_chunks::<8>().0[i])))
            .collect();
        Some((
            Data::new(index, Store::File(Mutex::new(f))),
            rep.to_vec(),
        ))
    }
    pub fn frames(&self) -> usize {
        self.index.len()
    }
    /// Particles alive at each frame.
    pub fn counts(&self) -> impl Iterator<Item = usize> + '_ {
        self.index.iter().map(|e| e[2] as usize)
    }
    pub fn bytes(&self) -> u64 {
        self.index.iter().map(|e| e[1]).sum()
    }
    pub fn read(&self, k: usize) -> Result<Arc<FrameOut>, String> {
        let bad = || "the particle bake is damaged: run `kiln sim --fresh`".to_string();
        if let Some((_, f)) = self.last.lock().map_err(|_| bad())?.iter().find(|x| x.0 == k) {
            return Ok(f.clone());
        }
        let e = self
            .index
            .get(k)
            .ok_or("no such frame in the particle bake")?;
        let raw;
        let b = match &self.store {
            Store::Mem(m) => {
                let a = e[0] as usize - MAGIC.len();
                m.get(a..a + e[1] as usize).ok_or_else(bad)?
            }
            Store::File(f) => {
                let mut f = f.lock().map_err(|_| bad())?;
                let mut v = vec![0u8; e[1] as usize];
                read_at(&mut f, e[0], &mut v).map_err(|e| format!("particle bake: {e}"))?;
                raw = v;
                &raw[..]
            }
        };
        if !self.good[k].load(Ordering::Relaxed) {
            if sum(b) != e[3] {
                return Err(bad());
            }
            self.good[k].store(true, Ordering::Relaxed);
        }
        let f = Arc::new(FrameOut::decode(b, e[2] as usize).ok_or_else(bad)?);
        let mut l = self.last.lock().map_err(|_| bad())?;
        if l.len() >= HOLD {
            l.remove(0);
        }
        l.push((k, f.clone()));
        Ok(f)
    }
}

/// Where the picture is taken from (Z-up world).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub pos: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    /// Looking direction.
    pub fwd: [f32; 3],
}

/// A corner of a quad.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vert {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// Image coordinates, v down (glTF).
    pub uv: [f32; 2],
    /// [`pack_rgb`].
    pub rgb: u32,
    /// [`pack_look`].
    pub look: u32,
}

/// A mesh copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    /// Index into the system's `inst` list.
    pub which: u32,
    pub id: u32,
    /// Rotation and scale, row by row, then the place.
    pub mat: [[f32; 4]; 3],
    pub rgb: u32,
    pub look: u32,
}

/// A baked particle system of a lowered scene.
#[derive(Clone, Debug)]
pub struct Cloud {
    /// The object that stands for it, in the lowered scene.
    pub host: Id,
    pub name: String,
    pub p: Arc<Particles>,
    /// `inst`: the lowered scene's copies of the source objects, one for each.
    pub protos: Vec<Id>,
    /// Rotation and scale each source object has in the scene.
    pub shapes: Vec<[[f32; 3]; 3]>,
    /// How each of them lies on a surface.
    pub bodies: Vec<Body>,
    /// Lights of the lowered scene carry its glow, so diffuse surfaces must not catch it from the particles as well.
    pub lit: bool,
    /// Names of those lights.
    pub lamps: Vec<String>,
    /// Cards show one of the built-in puffs.
    pub puff: bool,
    pub start: i32,
    pub fps: f32,
    pub data: Arc<Data>,
}

impl Cloud {
    /// Is it the same system with the same frames? Their check sums are compared, not the particles.
    pub fn same(&self, b: &Cloud) -> bool {
        let Cloud { host, name, p, protos, shapes, bodies, lit, lamps, puff, start, fps, data } = self;
        (host, name, p, protos, shapes, bodies) == (&b.host, &b.name, &b.p, &b.protos, &b.shapes, &b.bodies)
            && (lit, lamps, puff, start, fps) == (&b.lit, &b.lamps, &b.puff, &b.start, &b.fps)
            && data.index == b.data.index
    }
}

/// How the rows of [`Instance::mat`] change until the middle of a shutter, and after it.
pub type InstanceStep = [[[f32; 4]; 3]; 2];

/// Where particle `id` is in `f`, which it probably left at about `i`.
fn same(f: &FrameOut, id: u32, i: usize) -> Option<usize> {
    if f.id.get(i) == Some(&id) {
        return Some(i);
    }
    f.id.binary_search(&id).ok()
}

type V = [f32; 3];
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mad(a: V, b: V, s: f32) -> V {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: V, or: V) -> V {
    let l = dot(a, a).sqrt();
    if l > 1e-12 && l.is_finite() {
        a.map(|x| x / l)
    } else {
        or
    }
}
/// Any direction at right angles to `a`.
fn side(a: V) -> V {
    unit(
        cross(
            a,
            if a[2].abs() < 0.9 {
                [0.0, 0.0, 1.0]
            } else {
                [1.0, 0.0, 0.0]
            },
        ),
        [1.0, 0.0, 0.0],
    )
}
/// Rotate `v` about the unit axis `k`.
fn turn(v: V, k: V, a: f32) -> V {
    let (s, c) = a.sin_cos();
    let q = cross(k, v);
    let d = dot(k, v) * (1.0 - c);
    [
        v[0] * c + q[0] * s + k[0] * d,
        v[1] * c + q[1] * s + k[1] * d,
        v[2] * c + q[2] * s + k[2] * d,
    ]
}
fn sphere(u: f32, w: f32) -> V {
    let z = 1.0 - 2.0 * u;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let (s, c) = (w * std::f32::consts::TAU).sin_cos();
    [r * c, r * s, z]
}

/// Seconds a landed copy takes to topple onto its flat side.
pub const TOPPLE: f32 = 0.3;

/// A direction as a whole number below 2^24, which an `f32` holds exactly (octahedral, 12 bits each).
pub fn pack_dir(n: [f32; 3]) -> u32 {
    let l = n[0].abs() + n[1].abs() + n[2].abs();
    if l <= 0.0 || !l.is_finite() {
        return pack_dir([0.0, 0.0, 1.0]);
    }
    let (mut x, mut y) = (n[0] / l, n[1] / l);
    if n[2] < 0.0 {
        let s = |v: f32| if v < 0.0 { -1.0 } else { 1.0 };
        (x, y) = ((1.0 - y.abs()) * s(x), (1.0 - x.abs()) * s(y));
    }
    let q = |v: f32| ((v * 2047.0).round() + 2047.0) as u32;
    q(x) | q(y) << 12
}

/// Inverse of [`pack_dir`].
///
/// ```
/// use kiln_phys::cloud::{pack_dir, unpack_dir};
/// for n in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.6, -0.8, 0.0], [-0.48, 0.6, -0.64]] {
///     let m = unpack_dir(pack_dir(n));
///     assert!((0..3).all(|a| (m[a] - n[a]).abs() < 1e-3), "{n:?} {m:?}");
/// }
/// ```
pub fn unpack_dir(v: u32) -> [f32; 3] {
    let q = |v: u32| (v & 4095) as f32 / 2047.0 - 1.0;
    let (x, y) = (q(v), q(v >> 12));
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    let s = |v: f32| if v < 0.0 { v + t } else { v - t };
    unit([s(x), s(y), z], [0.0, 0.0, 1.0])
}

/// Direction out of the surface and how far a copy has toppled onto it, 0..1.
pub fn pack_lay(dir: u32, share: f32) -> u32 {
    dir << 8 | (share.clamp(0.0, 1.0) * 255.0).round() as u32
}

/// What contact needs of a mesh: its outermost points, turned and scaled as the object is, and the ways up it can lie.
///
/// ```
/// // a folded leaf, a cube and a stick, each dropped 200 ways, lie with their middle as low as the shape allows
/// use kiln_phys::cloud::{pose, Body};
/// let grid = |f: &dyn Fn(f32, f32) -> [f32; 3]| -> Vec<[f32; 3]> {
///     (0..81).map(|i| f((i % 9) as f32 / 4.0 - 1.0, (i / 9) as f32 / 4.0 - 1.0)).collect()
/// };
/// let leaf = grid(&|x, y| [0.28 * x * (1.0 - y * y * 0.7), 0.3 * x.abs() + 0.1 * y * y, 0.55 * y]);
/// let cube = grid(&|x, y| [x.signum(), y.signum(), if x.abs() > 0.5 { 1.0 } else { -1.0 }]);
/// let stick = grid(&|x, y| [(x * 3.2).cos() * 0.05, (x * 3.2).sin() * 0.05, y]);
/// for (name, shape, limit) in [("leaf", leaf, 0.21), ("cube", cube, 1.2), ("stick", stick, 0.08)] {
///     let one = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
///     let b = Body::new(shape.iter().copied(), &one);
///     let mid: [f32; 3] = std::array::from_fn(|a| shape.iter().map(|p| p[a]).sum::<f32>() / 81.0);
///     for id in 0..200 {
///         let up = [0.0, 0.0, 1.0];
///         let c = pose(&Default::default(), id, 0.0, up, Some(&b), Some((up, 1.0)));
///         let high = b.height(&c, up) + (0..3).map(|k| c[k][2] * mid[k]).sum::<f32>();
///         assert!(high < limit, "{name} {id}: middle {high} over the floor");
///     }
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub points: Vec<[f32; 3]>,
    /// Ways up it can lie: directions that point out of the surface then. None for a ball.
    rests: Vec<V>,
    /// Farthest point from the origin.
    pub radius: f32,
}

impl Body {
    pub fn new(points: impl Iterator<Item = [f32; 3]> + Clone, shape: &[[f32; 3]; 3]) -> Body {
        let put = |p: V| shape.map(|r| dot(r, p));
        // extents along the object's own axes
        let ax: [V; 3] = std::array::from_fn(|k| unit(shape.map(|r| r[k]), [0.0, 0.0, 1.0]));
        let mut span = [[f32::MAX, f32::MIN]; 3];
        for p in points.clone().map(put) {
            for (s, a) in span.iter_mut().zip(ax) {
                let d = dot(p, a);
                *s = [s[0].min(d), s[1].max(d)];
            }
        }
        let ext = span.map(|s| (s[1] - s[0]).max(1e-9));
        let mut out: Vec<V> = vec![];
        for k in 0..27 {
            let d = [k % 3, k / 3 % 3, k / 9].map(|v| v as f32 - 1.0);
            // the direction in a box made equal on all sides, so thin things get points all round their rim
            let d = (0..3).fold([0.0; 3], |s, a| mad(s, ax[a], d[a] / ext[a]));
            let far = points
                .clone()
                .map(put)
                .map(|p| (dot(p, d), p))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, p)) = far.filter(|f| f.1.iter().all(|v| v.is_finite())) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        let radius = out.iter().map(|p| dot(*p, *p).sqrt()).fold(0.0, f32::max);
        let n = points.clone().count().max(1) as f32;
        let mid = points.map(put).fold([0.0; 3], |s, p| mad(s, p, 1.0 / n));
        Body {
            rests: rests(&out, mid),
            points: out,
            radius,
        }
    }
    /// How far the origin is from a surface with normal `n` when the body, turned by the columns `c`, touches it.
    pub fn height(&self, c: &[[f32; 3]; 3], n: [f32; 3]) -> f32 {
        let q = c.map(|c| -dot(c, n));
        self.points.iter().map(|p| dot(*p, q)).fold(0.0, f32::max)
    }
}

/// The faces of the hull around `p` that a body with its middle at `mid` can come to lie on: the one that brings the
/// middle closest to the surface and those nearly as good.
fn rests(p: &[V], mid: V) -> Vec<V> {
    let sub = |a: V, b: V| mad(a, b, -1.0);
    let size = p
        .iter()
        .map(|q| dot(sub(*q, mid), sub(*q, mid)).sqrt())
        .fold(0.0, f32::max);
    let mut faces: Vec<(f32, V)> = vec![];
    for i in 0..p.len() {
        for j in 0..i {
            for k in 0..j {
                let n = cross(sub(p[j], p[i]), sub(p[k], p[i]));
                if dot(n, n).sqrt() < 1e-4 * size * size {
                    continue;
                }
                let n = unit(n, [0.0, 0.0, 1.0]);
                for up in [n, n.map(|v| -v)] {
                    // all of it above the plane through the three
                    if p.iter().all(|q| dot(sub(*q, p[i]), up) > -1e-4 * size) {
                        faces.push((dot(sub(mid, p[i]), up), up));
                    }
                }
            }
        }
    }
    let low = faces.iter().map(|f| f.0).fold(f32::MAX, f32::min);
    if low > 0.8 * size {
        return vec![];
    }
    let mut out: Vec<V> = vec![];
    for (_, up) in faces.iter().filter(|f| f.0 <= 1.25 * low + 0.02 * size) {
        if out.iter().all(|o| dot(*o, *up) < 0.9999) {
            out.push(*up);
        }
    }
    out
}

/// Which source object copy `id` is of.
pub fn pick(p: &Particles, id: u32, n: usize) -> usize {
    ((rand(p.seed, id, 33) * n as f32) as usize).min(n.max(1) - 1)
}

/// Columns of a copy's rotation. `lay` = the surface's normal and how far it has toppled.
pub fn pose(
    p: &Particles,
    id: u32,
    spun: f32,
    vel: [f32; 3],
    body: Option<&Body>,
    lay: Option<([f32; 3], f32)>,
) -> [[f32; 3]; 3] {
    let a = rand(p.seed, id, 30) * std::f32::consts::TAU + spun;
    let z: V = [0.0, 0.0, 1.0];
    match p.align {
        Align::Vel => {
            let d = unit(vel, z);
            let s = turn(side(d), d, a);
            return [s, cross(d, s), d];
        }
        Align::Up => {
            let s = turn([1.0, 0.0, 0.0], z, a);
            return [s, cross(z, s), z];
        }
        _ => {}
    }
    let k = sphere(rand(p.seed, id, 31), rand(p.seed, id, 32));
    let d = sphere(rand(p.seed, id, 34), rand(p.seed, id, 35));
    let (d, s) = (turn(d, k, a), turn(side(d), k, a));
    let c = [s, cross(d, s), d];
    let (Some(b), Some((n, t))) = (body, lay) else {
        return c;
    };
    let world = |v: V| std::array::from_fn(|r| (0..3).map(|j| c[j][r] * v[j]).sum::<f32>());
    // over to the way up that is closest to how it came down
    let ups = b.rests.iter().map(|x| world(*x));
    let Some(from) = ups.max_by(|a, b| dot(*a, n).total_cmp(&dot(*b, n))) else {
        return c;
    };
    let to = n;
    let angle = dot(from, to).clamp(-1.0, 1.0).acos() * t * t * (3.0 - 2.0 * t);
    let k = unit(cross(from, to), side(from));
    c.map(|v| turn(v, k, angle))
}

/// Rows and columns of the built-in picture of puffs.
pub const PUFFS: u32 = 4;

/// Cards without a picture of their own.
pub fn plain(p: &Particles) -> bool {
    p.draw == Draw::Card && p.mat.is_none() && p.flip.is_none()
}

impl Cloud {
    /// Quads one particle takes.
    pub fn quads_each(&self) -> usize {
        match self.p.draw {
            Draw::Trail => {
                ((self.p.trail * self.fps).ceil().max(1.0) as usize * SEGS_PER_FRAME).min(MAX_SEGS)
            }
            _ => 1,
        }
    }

    /// Most particles of any frame.
    pub fn peak(&self) -> usize {
        self.data.counts().max().unwrap_or(0)
    }

    /// The particles at time `f` (in frames; between two frames those alive in both move on a straight line).
    pub fn at(&self, f: f64) -> Result<Arc<FrameOut>, String> {
        let k = (f - self.start as f64).clamp(0.0, self.data.frames().saturating_sub(1) as f64);
        let (a, t) = (k.floor(), k.fract() as f32);
        let o = self.data.read(a as usize)?;
        if t <= 1e-4 {
            return Ok(o);
        }
        let n = self.data.read(a as usize + 1)?;
        // one that dies before the next frame goes on as it came
        let gone = (0..o.len())
            .into_par_iter()
            .with_min_len(1 << 14)
            .any(|i| same(&n, o.id[i], i).is_none());
        let before = (gone && a >= 1.0)
            .then(|| self.data.read(a as usize - 1))
            .transpose()?;
        let mix = |a: &mut Vec<f32>, col: &(dyn Fn(&FrameOut) -> Option<&[f32]> + Sync)| {
            a.par_iter_mut()
                .with_min_len(1 << 14)
                .enumerate()
                .for_each(|(i, a)| {
                    let of = |f: &FrameOut| Some(col(f)?[same(f, o.id[i], i)?]);
                    let step = of(&n)
                        .map(|b| b - *a)
                        .or_else(|| Some(*a - of(before.as_deref()?)?));
                    *a += step.unwrap_or(0.0) * t;
                })
        };
        let mut m = (*o).clone();
        for c in 0..3 {
            mix(&mut m.pos[c], &|f| Some(&f.pos[c]));
        }
        if let Some(a) = &mut m.turn {
            mix(a, &|f| f.turn.as_deref());
        }
        Ok(Arc::new(m))
    }

    /// The states `df` frames before and after `f` (whichever the bake has), to follow the particles of `f` through an
    /// open shutter.
    fn around(&self, f: f64, df: f64) -> Result<[Option<Arc<FrameOut>>; 2], String> {
        let end = self.start as f64 + self.data.frames().saturating_sub(1) as f64;
        let at = |g: f64| {
            (g >= self.start as f64 - 1e-6 && g <= end + 1e-6)
                .then(|| self.at(g))
                .transpose()
        };
        Ok([at(f - df)?, at(f + df)?])
    }

    /// How the particles of time `f` move within a shutter that opens `df` frames before and closes `df` after: for
    /// each quad system's particle the step from its opening place to its place at `f`, and from there to its closing
    /// place. One that is born or dies on the way keeps the speed of the part it lives in. `every`: only one in so many.
    pub fn steps(&self, f: f64, df: f64, every: usize) -> Result<Vec<[V; 2]>, String> {
        let now = self.at(f)?;
        let near = self.around(f, df)?;
        let every = every.max(1);
        let sec = (df / self.fps.max(1e-6) as f64) as f32;
        Ok((0..now.len().div_ceil(every))
            .into_par_iter()
            .with_min_len(1024)
            .map(|k| {
                let i = k * every;
                let x = [now.pos[0][i], now.pos[1][i], now.pos[2][i]];
                let [a, b] = near.each_ref().map(|n| {
                    let n = n.as_ref()?;
                    let j = same(n, now.id[i], i)?;
                    Some([n.pos[0][j], n.pos[1][j], n.pos[2][j]])
                });
                let (a, b) = (a.map(|a| sub(x, a)), b.map(|b| sub(b, x)));
                let v = || {
                    now.vel
                        .as_ref()
                        .map_or([0.0; 3], |v| [0, 1, 2].map(|c| v[c][i] * sec))
                };
                let s = [a.or(b).unwrap_or_else(v), b.or(a).unwrap_or_else(v)];
                if s.iter().flatten().all(|v| v.is_finite()) {
                    s
                } else {
                    [[0.0; 3]; 2]
                }
            })
            .collect())
    }

    /// The same for mesh copies: how the rows of each [`Instance::mat`] change, turning included.
    pub fn instance_steps(&self, f: f64, df: f64) -> Result<Vec<InstanceStep>, String> {
        let now = self.at(f)?;
        let near = self.around(f, df)?;
        Ok((0..now.len())
            .into_par_iter()
            .with_min_len(1024)
            .map(|i| {
                let x = self.instance(&now, i).mat;
                let [a, b] = near.each_ref().map(|n| {
                    let n = n.as_ref()?;
                    Some(self.instance(n, same(n, now.id[i], i)?).mat)
                });
                let less = |a: [[f32; 4]; 3], b: [[f32; 4]; 3]| -> [[f32; 4]; 3] {
                    std::array::from_fn(|r| std::array::from_fn(|c| a[r][c] - b[r][c]))
                };
                let (a, b) = (a.map(|a| less(x, a)), b.map(|b| less(b, x)));
                let s = [a.or(b).unwrap_or_default(), b.or(a).unwrap_or_default()];
                if s.iter().flatten().flatten().all(|v| v.is_finite()) {
                    s
                } else {
                    Default::default()
                }
            })
            .collect())
    }

    /// Drawn round and soft at the rim by the material, not by a texture.
    pub fn round(&self) -> bool {
        matches!(self.p.draw, Draw::Dot | Draw::Streak | Draw::Trail)
            || (plain(&self.p) && !self.puff)
    }

    /// Write the quads of time `f` as `conv(corner)`, four corners each (triangles 0 1 2 and 0 2 3), and return how
    /// many quads there are. `out` must hold `4 * quads_each() * peak()`.
    pub fn quads<T: Send>(
        &self,
        f: f64,
        view: &View,
        out: &mut [T],
        conv: impl Fn(&Vert) -> T + Sync,
    ) -> Result<usize, String> {
        let fr = self.at(f)?;
        let each = self.quads_each();
        let n = fr.len().min(out.len() / (4 * each));
        if self.p.draw == Draw::Trail {
            return self.trails(f, &fr, n, each, view, out, conv);
        }
        let p = &*self.p;
        out[..4 * n]
            .par_chunks_mut(4 * 1024)
            .enumerate()
            .for_each(|(c, part)| {
                for (j, q) in part.chunks_mut(4).enumerate() {
                    let i = c * 1024 + j;
                    let x = [fr.pos[0][i], fr.pos[1][i], fr.pos[2][i]];
                    let id = fr.id[i];
                    let to = unit(sub(view.pos, x), view.fwd.map(|v| -v));
                    let s = fr.size[i];
                    let v = fr.vel.as_ref().map(|v| [v[0][i], v[1][i], v[2][i]]);
                    // half axes of the quad, and its middle
                    let (mut mid, mut a, mut b) = match p.draw {
                        Draw::Streak => {
                            let v = v.unwrap_or_default();
                            let along = v.map(|v| v * p.stretch);
                            let len = dot(along, along).sqrt();
                            let d = unit(along, view.up);
                            let w = unit(cross(d, to), view.right);
                            // seen end on it is still a dot
                            (
                                mad(x, along, -0.5),
                                w.map(|v| v * s),
                                d.map(|v| v * (len * 0.5 + s)),
                            )
                        }
                        Draw::Dot => (x, view.right.map(|v| v * s), view.up.map(|v| v * s)),
                        _ => {
                            let a = rand(p.seed, id, 30) * std::f32::consts::TAU
                                + fr.turn.as_ref().map_or(0.0, |t| t[i]);
                            let (r, u) = match p.align {
                                Align::Vel => {
                                    let d = unit(v.unwrap_or_default(), view.up);
                                    (unit(cross(d, to), view.right), d)
                                }
                                Align::Up => {
                                    let z = [0.0, 0.0, 1.0];
                                    (turn([1.0, 0.0, 0.0], z, a), z)
                                }
                                Align::Tumble => {
                                    let k = sphere(rand(p.seed, id, 31), rand(p.seed, id, 32));
                                    (
                                        turn(side(k), k, a),
                                        turn(unit(mad(k, cross(k, side(k)), 1.0), k), k, a),
                                    )
                                }
                                // a still flipbook keeps its up; others turn
                                Align::Auto
                                    if p.flip.is_some() || (p.spin == [0.0; 2] && !self.puff) =>
                                {
                                    (view.right, view.up)
                                }
                                Align::Auto => {
                                    (turn(view.right, view.fwd, a), turn(view.up, view.fwd, a))
                                }
                            };
                            (x, r.map(|v| v * s * 0.5), u.map(|v| v * s * 0.5))
                        }
                    };
                    // anything not drawable shrinks to nothing
                    if s <= 0.0 || !mid.iter().chain(&a).chain(&b).all(|v| v.is_finite()) {
                        (mid, a, b) = (x, [0.0; 3], [0.0; 3]);
                    }
                    let face = unit(cross(a, b), to);
                    let face = if dot(face, to) < 0.0 {
                        face.map(|v| -v)
                    } else {
                        face
                    };
                    let (uo, us) = match p.flip {
                        Some([c, r, _]) => {
                            let k = (fr.cell[i].max(0.0) as u32) % (c * r) as u32;
                            (
                                [(k % c as u32) as f32 / c, (k / c as u32) as f32 / r],
                                [1.0 / c, 1.0 / r],
                            )
                        }
                        None if self.puff => {
                            let n = PUFFS;
                            let k = ((rand(p.seed, id, 36) * (n * n) as f32) as u32).min(n * n - 1);
                            let s = 1.0 / n as f32;
                            ([(k % n) as f32 * s, (k / n) as f32 * s], [s, s])
                        }
                        None => ([0.0; 2], [1.0; 2]),
                    };
                    for (o, (h, v)) in
                        q.iter_mut()
                            .zip([(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)])
                    {
                        let normal = if p.soft && p.align != Align::Tumble {
                            // a ball's normals, so light from the side shades it like a puff
                            unit(
                                mad(mad(face, unit(a, face), h * 0.8), unit(b, face), v * 0.8),
                                face,
                            )
                        } else {
                            face
                        };
                        *o = conv(&Vert {
                            pos: mad(mad(mid, a, h), b, v),
                            normal,
                            uv: [
                                uo[0] + (h * 0.5 + 0.5) * us[0],
                                uo[1] + (0.5 - v * 0.5) * us[1],
                            ],
                            rgb: fr.rgb[i],
                            look: fr.look[i],
                        });
                    }
                }
            });
        Ok(n)
    }

    #[allow(clippy::too_many_arguments)]
    fn trails<T: Send>(
        &self,
        f: f64,
        now: &FrameOut,
        n: usize,
        each: usize,
        view: &View,
        out: &mut [T],
        conv: impl Fn(&Vert) -> T + Sync,
    ) -> Result<usize, String> {
        // the path so far, newest first: this moment, then whole frames
        let k = (f - self.start as f64).clamp(0.0, self.data.frames().saturating_sub(1) as f64);
        let mut past = vec![];
        let mut a = k.ceil() - 1.0;
        while a >= 0.0
            && k - a < (self.p.trail * self.fps) as f64 + 1.0
            && past.len() * SEGS_PER_FRAME < each + SEGS_PER_FRAME
        {
            past.push(((k - a) as f32 / self.fps, self.data.read(a as usize)?));
            a -= 1.0;
        }
        let find = |fr: &FrameOut, i: usize| fr.id.binary_search(&now.id[i]).ok();
        let vel = |fr: &FrameOut, j: usize| {
            fr.vel
                .as_ref()
                .map_or([0.0; 3], |v| [v[0][j], v[1][j], v[2][j]])
        };
        let place = |fr: &FrameOut, j: usize| [fr.pos[0][j], fr.pos[1][j], fr.pos[2][j]];
        let long = self.p.trail.max(1e-4);
        out[..4 * n * each]
            .par_chunks_mut(4 * each)
            .enumerate()
            .for_each(|(i, q)| {
                // points of the ribbon: (seconds ago, place)
                let mut pts: Vec<(f32, V)> = Vec::with_capacity(each + 1);
                let (mut t1, mut p1, mut v1) = (0.0f32, place(now, i), vel(now, i));
                pts.push((0.0, p1));
                'path: for (t0, fr) in &past {
                    let Some(j) = find(fr, i) else { break };
                    let (p0, v0) = (place(fr, j), vel(fr, j));
                    let h = t0 - t1;
                    for s in 1..=SEGS_PER_FRAME {
                        let u = s as f32 / SEGS_PER_FRAME as f32;
                        let ago = t1 + h * u;
                        // back in time: cubic through both places and speeds
                        let (u2, u3) = (u * u, u * u * u);
                        let (a, b, c, d) = (
                            2.0 * u3 - 3.0 * u2 + 1.0,
                            u3 - 2.0 * u2 + u,
                            3.0 * u2 - 2.0 * u3,
                            u3 - u2,
                        );
                        let p = std::array::from_fn(|k| {
                            a * p1[k] - b * h * v1[k] + c * p0[k] - d * h * v0[k]
                        });
                        if ago >= long || pts.len() > each {
                            if pts.len() <= each {
                                let (t, l) = pts[pts.len() - 1];
                                let w = ((long - t) / (ago - t).max(1e-9)).clamp(0.0, 1.0);
                                pts.push((long, mad(l, sub(p, l), w)));
                            }
                            break 'path;
                        }
                        pts.push((ago, p));
                    }
                    (t1, p1, v1) = (*t0, p0, v0);
                }
                let [o, g] = unpack_look(now.look[i]);
                let at = |k: usize| -> (V, V, V, f32) {
                    let k = k.min(pts.len() - 1);
                    let (t, p) = pts[k];
                    let d = unit(
                        sub(
                            pts[k.saturating_sub(1)].1,
                            pts[(k + 1).min(pts.len() - 1)].1,
                        ),
                        view.up,
                    );
                    let to = unit(sub(view.pos, p), view.fwd.map(|v| -v));
                    (p, unit(cross(d, to), view.right), to, 1.0 - t / long)
                };
                for (s, c) in q.chunks_mut(4).enumerate() {
                    let (a, b) = (at(s), at(s + 1));
                    for (o2, ((p, w, to, fade), h)) in
                        c.iter_mut()
                            .zip([(a, -1.0f32), (a, 1.0), (b, 1.0), (b, -1.0)])
                    {
                        // thins out and fades towards the end
                        let r = now.size[i] * (0.3 + 0.7 * fade);
                        *o2 = conv(&Vert {
                            pos: mad(p, w, h * r),
                            normal: to,
                            uv: [h * 0.5 + 0.5, 0.5],
                            rgb: now.rgb[i],
                            look: pack_look(o * fade, g),
                        });
                    }
                }
            });
        Ok(n * each)
    }

    /// Mesh copies at time `f`.
    pub fn instances(&self, f: f64) -> Result<Vec<Instance>, String> {
        let fr = self.at(f)?;
        Ok((0..fr.len())
            .into_par_iter()
            .with_min_len(1024)
            .map(|i| self.instance(&fr, i))
            .collect())
    }

    /// The `i`th particle of `fr` as a copy.
    pub fn instance(&self, fr: &FrameOut, i: usize) -> Instance {
        let p = &*self.p;
        let id = fr.id[i];
        let which = pick(p, id, self.shapes.len().max(1));
        let lay = fr.lay.as_ref().map_or(0, |l| l[i]);
        let c = pose(
            p,
            id,
            fr.turn.as_ref().map_or(0.0, |t| t[i]),
            fr.vel
                .as_ref()
                .map_or([0.0; 3], |v| [v[0][i], v[1][i], v[2][i]]),
            self.bodies.get(which),
            (lay & 255 != 0).then(|| (unpack_dir(lay >> 8), (lay & 255) as f32 / 255.0)),
        );
        let m = self.shapes.get(which).copied().unwrap_or([
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ]);
        let s = fr.size[i];
        let mat = std::array::from_fn(|r| {
            let w = |k: usize| (0..3).map(|j| c[j][r] * m[j][k]).sum::<f32>() * s;
            [w(0), w(1), w(2), fr.pos[r][i]]
        });
        Instance {
            which: which as u32,
            id,
            mat,
            rgb: fr.rgb[i],
            look: fr.look[i],
        }
    }
}

/// Rotation and scale of a world matrix, for [`Cloud::shapes`].
pub fn shape_of(m: &math::Mat4) -> [[f32; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| m[i][j] as f32))
}

/// Most bakes kept per project.
pub const KEEP: usize = 24;

/// Remove the oldest particle bakes in `dir` beyond [`KEEP`], never those of `key`.
pub fn prune(dir: &Path, key: &str) {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // only names this module writes: 32 hex digits, a dash, a number, .prt
        .filter(|p| {
            p.extension().is_some_and(|e| e == "prt")
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.split_once('-'))
                    .is_some_and(|(k, n)| {
                        k != key
                            && k.len() == 32
                            && k.bytes().all(|c| c.is_ascii_hexdigit())
                            && n.bytes().all(|c| c.is_ascii_digit())
                    })
        })
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    all.sort();
    let n = all.len().saturating_sub(KEEP);
    for (_, p) in all.into_iter().take(n) {
        let _ = std::fs::remove_file(p);
    }
}
