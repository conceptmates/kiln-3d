//! A scene as one light file for a game engine: `kiln export X.kiln -o X.glb --game`.
//!
//! A film may waste what a game may not. What stands still together becomes one node with one mesh: one draw call per
//! material. Nothing unused goes along, no triangle that a quarter of a pixel would not show, no picture sharper than
//! the screen. Physics has come to rest, rigs stand as at that frame; a scene with clips of its own keeps them, and what
//! they move stays a node. A body with joints or shapes stays one: its triangles are held to its poses, its clips lose the
//! keys nobody would miss. Materials made of nodes become plain pictures ([`crate::bake`]): no engine knows Kiln's nodes.
use crate::bake::{bake, brushed, covers, directions, joins, means, shaded, Job, Want, Whose};
use crate::export::{self, Parts};
use crate::flat;
use crate::shade::{self, Light, Matt, On, Shade, Under};
pub use crate::shade::{Beams, Seen};
use crate::{conv, extras, glb::Assets, load, rig, stage::Stage, three, Error};
use kiln_geo::lod;
use kiln_ir::math::{self, Mat4};
use kiln_ir::*;
use kiln_phys::setup::Hier;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

type V = [f64; 3];

/// Pixels across a metre one metre away: 1080 lines, 60 degrees.
const SHARP: f64 = 935.0;
/// Pixels a surface may be off where one looks at it.
const OFF: f64 = 0.25;
/// For a number of triangles that shows: so many times less are outlines and hard edges off than round surfaces.
const EDGE: f64 = 3.0;
/// Pixels a bone may be off for the keys that go: that adds up from bone to bone.
const STRAY: f64 = 0.1;
/// Copies in one node stay copies when joining them would add more triangles than this, and so many where a node can stand at
/// many places: then all of them are one draw call anyway.
const COPIES: usize = 50_000;
const LISTED: usize = 2_000;
/// Bytes from which on a file is worth a word on what weighs so much in it, and draw calls from which on one on joining them.
const HEAVY: usize = 500_000;
const MANY: usize = 8;
/// Most shapes to bump into per node, most corners of one (what Unreal and PhysX take).
const BOXES: usize = 16;
/// Megabytes of shapes a mesh may change between: a face has less, a sea with a shape for every frame has more.
const SHAPES: usize = 64;
/// Most see-through things that get a node of their own.
const PANES: usize = 64;
/// Metres from which on a place should not be one piece, and the squares that are good for one who walks there.
const PLACE: f64 = 100.0;
const SQUARE: f64 = 32.0;

/// From how far a body that moves is looked at, metres, if it is no small one: a face is seen from nearer than the rest of it.
const FACE: f64 = 0.3;
/// Moments looked at in each clip, and how many of all of them the triangles of a body are held to.
const MOMENTS: usize = 12;
const POSES: usize = 16;
/// So many more with every joint turned, and how far at most round each axis: a game brings clips of its own.
const TURNED: usize = 6;
const TURN: f64 = std::f64::consts::FRAC_PI_6;

/// The nearest one comes to a file of this size, metres: a small thing is picked up, until it is half as high as the screen.
fn nearest(whole: f64) -> f64 {
    (whole * 2.0).clamp(1e-4, FACE)
}

/// How near a thing of this size is looked at, metres.
fn near(size: f64, whole: f64) -> f64 {
    (size / 2.0).clamp(nearest(whole), 2.0)
}

/// Texels a metre of its pictures: one for two pixels from where it fills the height of the screen, or from a metre away: one may
/// stand as near to a floor or a wall.
fn dense(size: f64, whole: f64) -> f64 {
    SHARP / 2.0 / (size * 0.87).clamp(nearest(whole), 1.0)
}

/// The same for a body that moves: one for each pixel where its face, a sixth of it, fills the screen. Its eyes are small, and
/// everybody looks at them.
fn face(size: f64) -> f64 {
    SHARP / (size / 6.0).clamp(0.05, FACE)
}

/// Shapes to bump into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Solid {
    /// A box round every part.
    Box,
    /// Convex pieces that follow the shape.
    Hull,
}

/// Light that is worked out ahead of time and painted on what stands still.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// Where things touch and corners are deep, less light from all around.
    Shade,
    /// All the light of the scene, on materials that need no lamp in the game.
    Light,
}

/// Follows rays into a scene at a frame, in metres and with z up, and says what they bring: Kiln's path tracer, for `bake=light`.
pub type Trace<'a> = dyn FnMut(&Scene, f64, &Beams, &mut Assets) -> Result<Seen, String> + 'a;

/// Who reads the file. For these two the shapes to bump into get names, for all others they are numbers in the node's `extras`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Engine {
    #[default]
    Any,
    Godot,
    Unreal,
    /// three.js and Babylon.js: they know more than plain glTF, so the file is smaller ([`crate::three`]).
    Three,
}

/// What the file is for ([`WORDS`]).
#[derive(Clone, Debug, PartialEq)]
pub struct How {
    /// Most triangles; 0 = as many as its size needs.
    pub tris: usize,
    /// Levels for far away, each with half the triangles.
    pub lod: usize,
    /// The last level is a few flat pictures of the thing ([`crate::flat`]).
    pub card: bool,
    /// What stands still is cut into squares so wide, metres; 0 = stays whole.
    pub cell: f64,
    /// Widest picture.
    pub tex: usize,
    /// Texels per metre; 0 = by its size.
    pub dense: f64,
    pub frame: Option<f64>,
    pub solid: Option<Solid>,
    /// Nodes of their own: a name for all of them as one, and a selector.
    pub keep: Vec<(Option<String>, String)>,
    pub without: Vec<String>,
    /// Everything without a parent is a node of its own.
    pub each: bool,
    /// The middle of its footprint is its origin, its underside zero.
    pub base: bool,
    /// All opaque materials as one.
    pub one: bool,
    /// UVs, weights and turns in half the bytes: two for a number, as plain glTF allows. Normals in one byte would need
    /// `KHR_mesh_quantization`, and Godot 4.8 does not open a file with it.
    pub small: bool,
    pub lights: bool,
    pub engine: Engine,
    pub bake: Option<Paint>,
}

impl Default for How {
    fn default() -> How {
        How {
            tris: 0,
            lod: 0,
            card: false,
            cell: 0.0,
            tex: 2048,
            dense: 0.0,
            frame: None,
            solid: None,
            keep: vec![],
            without: vec![],
            each: false,
            base: false,
            one: false,
            small: false,
            lights: false,
            engine: Engine::Any,
            bake: None,
        }
    }
}

/// The words [`How::parse`] takes.
pub const WORDS: &str = "tris=N lod=N cell=METRES tex=PIXELS dense=TEXELS/M frame=N solid=box|hull keep=[NAME:]SELECTOR \
without=SELECTOR for=godot|unreal|three bake=shade|light card each base one small lights";

impl How {
    /// From words.
    ///
    /// ```
    /// use kiln_io::game::{How, Solid};
    /// let h = How::parse(&["tris=900", "solid=box", "keep=door:PartDoor*", "base"]).unwrap();
    /// assert_eq!((h.tris, h.solid, h.base), (900, Some(Solid::Box), true));
    /// assert_eq!(h.keep, [(Some("door".to_string()), "PartDoor*".to_string())]);
    /// assert!(How::parse(&["triangles=900"]).unwrap_err().contains("tris=N"));
    /// ```
    pub fn parse(words: &[impl AsRef<str>]) -> Result<How, String> {
        let mut h = How::default();
        for w in words {
            let w = w.as_ref();
            let (k, v) = w.split_once('=').unwrap_or((w, ""));
            let num = |lo: f64, hi: f64| {
                let x = v.parse::<f64>().ok().filter(|x| (lo..=hi).contains(x));
                x.ok_or_else(|| format!("{k}= takes a number from {lo} to {hi}"))
            };
            match k {
                "tris" => h.tris = num(1.0, 1e8)? as usize,
                "lod" => h.lod = num(0.0, 5.0)? as usize,
                "cell" => h.cell = num(1.0, 1e5)?,
                "tex" => h.tex = (num(16.0, 8192.0)? as usize).next_power_of_two(),
                "dense" => h.dense = num(1.0, 1e5)?,
                "frame" => h.frame = Some(num(-1e6, 1e6)?),
                "solid" => {
                    h.solid = Some(match v {
                        "box" => Solid::Box,
                        "hull" => Solid::Hull,
                        _ => return Err("solid=box or solid=hull".into()),
                    })
                }
                "for" => {
                    h.engine = match v {
                        "godot" => Engine::Godot,
                        "unreal" => Engine::Unreal,
                        "three" => Engine::Three,
                        _ => return Err("for=godot, for=unreal or for=three (three.js, Babylon.js); every other engine reads the file as it is".into()),
                    }
                }
                "bake" => {
                    h.bake = Some(match v {
                        "shade" => Paint::Shade,
                        "light" => Paint::Light,
                        _ => return Err("bake=shade or bake=light".into()),
                    })
                }
                "keep" if !v.is_empty() => {
                    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
                    h.keep.push(match v.split_once(':').filter(|x| word(x.0)) {
                        Some((n, s)) => (Some(n.into()), s.into()),
                        None => (None, v.into()),
                    });
                }
                "without" if !v.is_empty() => h.without.push(v.into()),
                "card" => h.card = true,
                "each" => h.each = true,
                "base" => h.base = true,
                "one" => h.one = true,
                "small" => h.small = true,
                "lights" => h.lights = true,
                _ => return Err(format!("no word '{w}' for a game file; there are: {WORDS}")),
            }
        }
        Ok(h)
    }
}

/// A finished file.
pub struct Game {
    pub glb: Vec<u8>,
    /// What is in it, what it cost and what was left out, line by line.
    pub says: Vec<String>,
}

/// What a game file cannot hold, and how often it was there.
#[derive(Default)]
pub(crate) struct Left(BTreeMap<String, usize>);

impl Left {
    pub(crate) fn add(&mut self, what: &str) {
        *self.0.entry(what.to_string()).or_default() += 1;
    }
}

/// A mesh as it is at the frame, in its own axes.
struct Shape {
    d: MeshData,
    /// Triangles it came with.
    had: usize,
}

/// One object that is drawn.
struct Thing {
    id: Id,
    shape: usize,
    mats: Vec<Id>,
    at: Mat4,
    /// Bent by joints: its points are in the world.
    free: bool,
}

/// A mesh that clips bend, by joints or shapes: it goes along in its own axes.
struct Bent {
    of: Vec<Id>,
    d: MeshData,
    mats: Vec<Id>,
    /// Names of its shapes.
    names: Vec<String>,
    had: usize,
    /// From its own axes into the world, as its joints hold it, and from there to each of them.
    at: Mat4,
    ibm: Vec<Mat4>,
    /// Its points in other moments, in its own axes.
    poses: Vec<Vec<[f32; 3]>>,
}

/// The scene at its frame.
struct Still {
    s: Scene,
    ix: HashMap<Id, usize>,
    tracks: Vec<Track>,
    frame: f64,
    /// Things that move, and bodies with a skeleton or shapes, which a game may move: they go along as they are.
    live: HashSet<Id>,
    raw: HashSet<Id>,
    /// How large all of it is, metres.
    whole: f64,
}

impl Still {
    fn object(&self, id: Id) -> Option<&Object> {
        self.ix.get(&id).map(|i| &self.s.objects[*i])
    }

    /// The objects above it, the nearest first.
    fn above(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors(self.object(id).and_then(|o| o.parent), |i| self.object(*i).and_then(|o| o.parent)).take(256)
    }

    /// From an object to one above it, when nothing between them moves. Never divides: that one may be scaled to nothing.
    fn between(&self, id: Id, up: Id) -> Option<Mat4> {
        let mut m = math::IDENTITY;
        for i in std::iter::once(id).chain(self.above(id)) {
            if i == up {
                return Some(m);
            }
            m = math::mat4_mul(&self.object(i)?.xf.matrix(), &m);
        }
        None
    }
}

/// A node of the file.
struct Node {
    name: String,
    /// The one above; the first node is above all.
    up: usize,
    /// Its place in the world; without scale, unless it moves or is one of many copies.
    at: Mat4,
    /// The object it stands for, and the same if its keys move it.
    id: Option<Id>,
    of: Option<Id>,
    /// It is one of many copies, which share a mesh: where each of its things stands in the axes of that mesh.
    copy: Option<Vec<(Id, Mat4)>>,
    /// One can see through it: engines sort such nodes one by one, so its copies stay nodes of their own.
    clear: bool,
    /// It is one square of a wide place.
    cut: bool,
    /// Asked for by `keep=`: a door, a lid. The game may move it.
    loose: bool,
    things: Vec<usize>,
    made: Option<usize>,
    /// Its mesh stands at all of these, each a place in this node; none: once, where the node is.
    places: Vec<Mat4>,
}

impl Node {
    fn new(name: &str, up: usize, at: Mat4, id: Option<Id>) -> Node {
        Node { name: name.into(), up, at, id, of: None, copy: None, clear: false, cut: false, loose: false, things: vec![], made: None, places: vec![] }
    }
}

/// All triangles of one node with one material.
pub(crate) struct Part {
    /// Number in [`Mats::list`].
    pub mat: usize,
    pub d: PrimData,
    /// The thing each triangle belongs to.
    pub from: Vec<u32>,
}

/// The mesh of a node, or of several equal ones.
struct Made {
    name: String,
    parts: Vec<Part>,
    /// Triangles before.
    had: usize,
    lo: V,
    hi: V,
    /// Meshes for far away.
    far: Vec<Far>,
    solids: Vec<Hard>,
}

/// What stands in for a mesh from so many metres on.
struct Far {
    d: MeshData,
    from: f64,
    /// Flat pictures have a material of their own; any other one has those of the parts, one by one.
    mat: Option<usize>,
}

/// A shape to bump into, in the axes of its node.
enum Hard {
    Box { at: V, turn: math::Quat, half: V },
    Hull(Vec<V>, Vec<[u32; 3]>),
}

/// The scene as a game file; `name` is its first node's.
///
/// ```
/// use kiln_io::{game, glb::Assets};
/// let t = "mat Red base=(1,0,0)\nmat Unused base=(0,1,0)\nmesh Box cube size=1\n\
///          obj A mesh=Box mat=Red\nobj B mesh=Box mat=Red pos=2,0,0\n";
/// let s = kiln_lang::parse(t).unwrap();
/// let g = game::export(&s, "crate", &game::How::default(), &mut Assets::new(".")).unwrap();
/// let d = gltf::Gltf::from_slice(&g.glb).unwrap();
/// assert_eq!((d.nodes().count(), d.materials().count(), d.meshes().next().unwrap().primitives().count()), (1, 1, 1));
/// ```
pub fn export(s: &Scene, name: &str, how: &How, assets: &mut Assets) -> Result<Game, Error> {
    export_with(s, name, how, assets, None)
}

/// [`export`] with what `bake=light` needs.
pub fn export_with(s: &Scene, name: &str, how: &How, assets: &mut Assets, trace: Option<&mut Trace>) -> Result<Game, Error> {
    let t0 = Instant::now();
    let light = how.bake == Some(Paint::Light);
    if light && trace.is_none() {
        return Err(Error::Ref("bake=light needs Kiln's path tracer, which is not in this program; bake=shade works without it".into()));
    }
    let mut left = Left::default();
    let mut st = stand(s, how, assets, &mut left)?;
    let (mut shapes, mut things, at, live) = take(&st, how, assets, &mut left)?;
    if things.is_empty() && live.is_empty() {
        return Err(Error::Ref("nothing to see for a game file: every mesh is hidden or left out".into()));
    }
    let mut clips: Vec<(String, Vec<Track>)> = vec![];
    for c in st.s.clips.iter().filter(|_| !st.live.is_empty()) {
        clips.push((c.name.clone(), load::clip_tracks(&st.s, c, assets)?.0));
    }
    let mut bent = bent(&st, &live, &clips, assets, &mut left)?;
    let mut mats = Mats::default();
    for own in things.iter().map(|t| &t.mats).chain(bent.iter().map(|b| &b.mats)) {
        for m in own.iter().map(|m| Some(*m)).chain(own.is_empty().then_some(None)) {
            mats.get(&st.s, m, &mut left);
        }
    }
    // a model that was brought in twice has two lines for every material too
    let mut first: HashMap<String, Id> = HashMap::new();
    for m in things.iter_mut().flat_map(|t| &mut t.mats) {
        *m = *first.entry(format!("{:?}", mats.of[&Some(*m)])).or_insert(*m);
    }
    let mut nodes = nodes(&st, name, how, &things, &at)?;
    let web = how.engine == Engine::Three;
    // a list is one more draw call: with `one` it has to save more
    let most = match (web, how.one) {
        (true, false) => LISTED,
        (true, true) => 5 * LISTED,
        _ => COPIES,
    };
    // every place has light of its own
    copies(&st, &mut nodes, &things, &shapes, &at, if light { usize::MAX } else { most });
    if how.lod > 0 || how.card {
        bodies(&mut nodes);
    }
    st.whole = size_of(&things, &shapes, &bent);
    unread(&things, &mut shapes, &mut bent, &mats);
    let off = OFF * fewer(&st, &nodes, &things, &mut shapes, &mut bent, how.tris);
    if how.base && live.is_empty() {
        stand_on_zero(&mut nodes, &things, &shapes, how.each);
    } else if how.base {
        left.add("base: a body that can move keeps its own origin");
    }
    let mut made = join(&st, &mut nodes, &things, &shapes, &mats, light);
    let still = made.len();
    made.extend(along(&st, &bent, things.len(), &mats));
    let whose = whose(&st, &nodes, &things, &shapes, &bent);
    let seconds = (st.frame / f64::from(st.s.timeline.fps.max(1e-3))) as f32;
    let want = Want { tex: how.tex, one: how.one || light, web, bake: how.bake, seconds, frame: st.frame as f32 };
    made.par_iter_mut().for_each(|m| directions(&mut m.parts, &mats));
    let shades = how.bake.map(|_| cast(&st, &nodes, &things, &shapes, &whose, &made[..still], &mats, &want, assets, light)).transpose().map_err(Error::Ref)?;
    let (mut lit, mut trace) = (None, trace);
    let mut dull = None;
    if let (Some((world, places)), Some(trace), true) = (&shades, trace.as_deref_mut(), light) {
        let moves = by_clips(&nodes);
        let still = nodes.iter().zip(moves).filter(|n| !n.1).flat_map(|n| &n.0.things).copied().collect();
        let (s, matt) = studio(&st, &things, &shapes, &still, &whose, &mats, &want, assets).map_err(Error::Ref)?;
        lit = lighten(&st, &at, (&s, &matt), &made, &mats, (world, places), &want, assets, trace).map_err(Error::Ref)?;
        dull = Some(s);
    }
    // where all solid materials become one, their pictures have room for it
    let mut under: Vec<Option<(Shade, Vec<Option<usize>>)>> = vec![];
    if let Some((world, places)) = shades.as_ref().filter(|_| how.one && !light) {
        for (m, place) in made.iter().zip(places) {
            let mut on: Vec<On> = vec![];
            let mut numbers = vec![None; m.parts.len()];
            for (p, k) in m.parts.iter().zip(&mut numbers) {
                if let Some((group, at)) = place.filter(|_| joins(&mats.list[p.mat])) {
                    *k = Some(on.len());
                    on.push(On { group, at, d: &p.d, from: &p.from, mat: p.mat });
                }
            }
            under.push((on.len() > 1).then(|| (Shade::new(world, &on, how.tex), numbers)));
        }
    }
    let mut jobs: Vec<Job> = vec![];
    for (i, m) in made.iter_mut().enumerate() {
        let size = wide(m.lo, m.hi);
        let (own, by) = if i < still { ([dense(size, st.whole); 2], 1.0) } else { ([face(size), SHARP / 2.0 / FACE], scale(&bent[i - still].at)) };
        let [dense, sharp] = if how.dense > 0.0 { [how.dense; 2] } else { own }.map(|d| d * by);
        let shade = under.get(i).and_then(Option::as_ref).map(|(s, on)| (Under::Shade(s), on.clone()));
        let light = lit.as_ref().and_then(|(l, on)| Some((Under::Light(l), on.get(i)?.clone())));
        jobs.push(Job { name: &m.name, dense, sharp, parts: &mut m.parts, under: shade.or(light) });
    }
    let mut pics = bake(&mut jobs, &mut mats, &whose, &want, assets, &mut left).map_err(Error::Ref)?;
    // pictures may have new places now, or a normal map
    made.par_iter_mut().for_each(|m| directions(&mut m.parts, &mats));
    if let (Some((world, places)), Some(trace), Some(s)) = (&shades, trace, dull) {
        let parts = made.iter_mut().zip(places).filter(|m| m.1.is_some()).flat_map(|m| &mut m.0.parts);
        let mut parts: Vec<&mut Part> = parts.filter(|p| crate::leaves::takes(&mats.list[p.mat])).collect();
        if !parts.is_empty() {
            let mut look = |b: &Beams, a: &mut Assets| trace(&s, st.frame, b, a);
            crate::leaves::lit(&mut parts, world.near(), name, &want, &whose, &mut mats, assets, &mut look).map_err(Error::Ref)?;
        }
    }
    no_brighter(&mut made, &mut mats, &mut left);
    let dark = match &shades {
        _ if light => Some(unlit(&st, lit.as_ref().map(|l| &l.0), &made, &mats)),
        Some((world, on)) => Some(darken(world, on, &mut made, &mut mats, name, &want, assets, &mut left).map_err(Error::Ref)?),
        None => None,
    };
    let still = squares(&mut nodes, &mut made, still, how.cell);
    if web {
        listed(&st, &mut nodes, how.cell);
    }
    made.par_iter_mut().enumerate().for_each(|(i, m)| {
        if i < still {
            levels(m, how.lod, st.whole);
        }
        for p in &mut m.parts {
            order(&mut p.d, None);
        }
        for d in m.far.iter_mut().flat_map(|f| &mut f.d.prims) {
            order(d, None);
        }
    });
    let mut none = None;
    if how.card {
        match cards(&nodes, &mut made, still, &mut mats, &want, assets)? {
            Ok(line) => pics.insert(0, line),
            Err(why) => none = Some(why),
        }
    }
    let mut had = HashSet::new();
    let first: Vec<(usize, usize)> = nodes.iter().enumerate().filter_map(|(n, x)| Some((n, x.made?))).filter(|x| had.insert(x.1)).collect();
    if let Some(k) = how.solid {
        let all = first.par_iter().map(|(n, m)| match k {
            Solid::Box => (*m, boxes(&st, &nodes, *n, &things, &shapes)),
            Solid::Hull => (*m, hulls(&made[*m])),
        });
        for (m, all) in all.collect::<Vec<_>>() {
            made[m].solids = all;
        }
    }
    let mut says = report(&nodes, &made, &bent, &mats);
    let widest = made[..still].iter().max_by(|a, b| across(a).total_cmp(&across(b)));
    if let Some(m) = widest.filter(|m| how.cell == 0.0 && across(m) > PLACE && fullest(m, SQUARE) < 0.5) {
        let wide = across(m);
        says.push(format!("{} is one piece, {wide:.0} m wide: cell={SQUARE:.0} cuts it into squares, and a game draws only those in view", m.name));
    }
    if how.cell > 0.0 {
        let n = made[..still].iter().map(|m| m.parts.iter().map(|p| p.d.indices.len() / 3).sum::<usize>());
        let (most, all) = n.fold((0, 0), |(most, all), n| (n.max(most), all + n));
        if still > 1 && most * 2 > all {
            let part = most * 100 / all;
            says.push(format!("cell={}: one square holds {part} % of the triangles, so a game hardly draws less, in more draw calls", how.cell));
        }
    }
    let one = |m: &Made| m.parts.iter().filter(|p| joins(&mats.list[p.mat])).count().saturating_sub(1);
    let (all, less) = (calls(&nodes, &made, &bent, |m| m.parts.len()), calls(&nodes, &made, &bent, one));
    if !how.one && all >= MANY && less * 2 >= all {
        let s = if all - less == 1 { "" } else { "s" };
        says.push(format!("one: {} draw call{s} instead of {}, with all solid materials on one set of pictures", n(all - less), n(all)));
    }
    if matches!(how.engine, Engine::Any | Engine::Three) && made.iter().any(|m| !m.far.is_empty()) {
        says.push("far away: three.js shows these only with a few lines of your page (docs/THREEJS.md, \"A game file in a page\")".into());
    }
    says.extend(none.map(|why| format!("card: {why}")));
    if off > OFF {
        let edge = off / EDGE;
        says.push(format!("tris={}: from near edges are up to {edge:.1} pixels off and round surfaces {off:.1}, without that number {OFF}", how.tris));
    }
    if !pics.is_empty() {
        let more = if pics.len() > 6 { format!("; and {} more", pics.len() - 6) } else { String::new() };
        says.push(format!("pictures: {}{more}", pics[..pics.len().min(6)].join("; ")));
    }
    says.extend(dark);
    let (glb, line, weighs) = write(&st, name, how, &nodes, &mut made, &bent, clips, &mats, assets, &mut left)?;
    says.extend(line);
    if glb.len() > HEAVY {
        says.push(weighs);
    }
    assets.made.clear();
    if !left.0.is_empty() {
        let l: Vec<String> = left.0.iter().map(|(k, c)| if *c > 1 { format!("{k} ({c})") } else { k.clone() }).collect();
        says.push(format!("left out: {}", l.join(", ")));
    }
    // the same words may go to a hundred scenes, so a name that is not there is no error
    for (word, sel) in how.without.iter().map(|x| ("without", x)).chain(how.keep.iter().map(|x| ("keep", &x.1))) {
        if select(&st.s, sel).is_ok_and(|v| v.iter().all(|i| st.object(*i).is_none())) {
            says.push(format!("{word}={sel}: no such object"));
        }
    }
    says[0] = format!("{} KB in {:.1} s: {}", n(glb.len().div_ceil(1024)), t0.elapsed().as_secs_f64(), says[0]);
    Ok(Game { glb, says })
}

/// How large all of it is, metres.
fn size_of(things: &[Thing], shapes: &[Shape], bent: &[Bent]) -> f64 {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for (d, at) in things.iter().map(|t| (&shapes[t.shape].d, &t.at)).chain(bent.iter().map(|b| (&b.d, &b.at))) {
        for p in d.prims.iter().flat_map(|p| &p.positions) {
            reach(&mut lo, &mut hi, math::mat4_point(at, p.map(f64::from)));
        }
    }
    wide(lo, hi)
}

/// Where every thing stands in its node and in the world.
fn whose(st: &Still, nodes: &[Node], things: &[Thing], shapes: &[Shape], bent: &[Bent]) -> Vec<Whose> {
    let mut of = vec![0; things.len()];
    for (n, x) in nodes.iter().enumerate() {
        x.things.iter().for_each(|t| of[*t] = n);
    }
    let one = |id: Id, d: &MeshData, into: Mat4, world: Mat4| {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in d.prims.iter().flat_map(|p| &p.positions) {
            reach(&mut lo, &mut hi, p.map(f64::from));
        }
        let size = std::array::from_fn(|j| (0..3).map(|i| world[i][j] * world[i][j]).sum::<f64>().sqrt());
        let name = st.object(id).map_or("", |o| o.name.as_str());
        Whose { into, world, size, lo, hi, rnd: kiln_mat::object_random(name) }
    };
    let still = things.iter().zip(of).map(|(t, n)| one(t.id, &shapes[t.shape].d, into(st, nodes, n, t), t.at));
    still.chain(bent.iter().map(|b| one(b.of[0], &b.d, math::IDENTITY, b.at))).collect()
}

/// A node and all above it.
fn line(nodes: &[Node], i: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(Some(i), |k| (*k > 0).then(|| nodes[*k].up))
}

/// Which nodes clips move.
fn by_clips(nodes: &[Node]) -> Vec<bool> {
    (0..nodes.len()).map(|i| line(nodes, i).any(|k| nodes[k].of.is_some())).collect()
}

/// What throws shade, in groups, and the group and the place of every mesh that gets some. What stands still is one group. What a
/// game may move is one by itself, and so is a mesh that stands at many places: it has only the shade that is the same at all of
/// them. What clips move throws none and gets none.
/// With `whole` all that no clip moves is one group: it gets the light of the place where it is.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn cast(st: &Still, nodes: &[Node], things: &[Thing], shapes: &[Shape], whose: &[Whose], made: &[Made], mats: &Mats, want: &Want, assets: &mut Assets, whole: bool) -> Result<(shade::World, Vec<Option<(usize, Mat4)>>), String> {
    let moves = by_clips(nodes);
    let loose: Vec<Option<usize>> = (0..nodes.len()).map(|i| line(nodes, i).filter(|k| nodes[*k].loose && !whole).last()).collect();
    let mut groups: Vec<Vec<usize>> = vec![vec![]];
    let mut of: HashMap<Option<usize>, usize> = HashMap::from([(None, 0)]);
    for i in (0..nodes.len()).filter(|i| !moves[*i]) {
        let g = *of.entry(loose[i]).or_insert_with(|| {
            groups.push(vec![]);
            groups.len() - 1
        });
        groups[g].extend(&nodes[i].things);
    }
    let mut uses: Vec<Vec<usize>> = vec![vec![]; made.len()];
    for (i, m) in nodes.iter().enumerate().filter_map(|(i, n)| Some((i, n.made?))) {
        uses[m].push(i);
    }
    let on = uses.iter().map(|uses| {
        let first = *uses.first().filter(|_| uses.iter().all(|i| !moves[*i]))?;
        if uses.len() == 1 && nodes[first].copy.is_none() {
            return Some((of[&loose[first]], nodes[first].at));
        }
        groups.push(nodes[first].things.clone());
        Some((groups.len() - 1, nodes[first].at))
    });
    let on = on.collect();
    let mut leaves: HashMap<(usize, usize, Option<Id>), f32> = HashMap::new();
    let mut all = vec![];
    for (t, who) in things.iter().zip(whose) {
        let d = &shapes[t.shape].d;
        let mut solid = vec![];
        for (i, p) in d.prims.iter().enumerate() {
            let id = t.mats.get(i).or(t.mats.last()).copied();
            let m = &mats.list[mats.of[&id].0];
            let glows = m.graph.is_none() && m.tex.iter().all(|t| t.slot != TexSlot::Emit) && m.emit.iter().any(|e| e * m.emit_strength > 0.0);
            solid.push(match id.and_then(|i| st.s.material(i)) {
                _ if glows || see_through(m) => 0.0,
                Some(own) if own.alpha == AlphaMode::Mask => match leaves.get(&(t.shape, i, id)) {
                    Some(x) => *x,
                    None => *leaves.entry((t.shape, i, id)).or_insert(covers(own, p, who, want, assets)?),
                },
                _ => 1.0,
            });
        }
        all.push(shade::Thing { shape: t.shape, d, at: &t.at, solid });
    }
    Ok((shade::World::new(all, &groups, st.whole), on))
}

/// Gives what stands still its shade; returns what is to be said about it.
#[allow(clippy::too_many_arguments)]
fn darken(world: &shade::World, places: &[Option<(usize, Mat4)>], made: &mut [Made], mats: &mut Mats, name: &str, want: &Want, assets: &mut Assets, left: &mut Left) -> Result<String, String> {
    let mut others: HashSet<usize> = HashSet::new();
    let mut with: HashSet<(usize, usize)> = HashSet::new();
    let mut on: Vec<On> = vec![];
    for (i, m) in made.iter().enumerate() {
        for (k, p) in m.parts.iter().enumerate().filter(|p| !mats.shaded.contains(&p.1.mat)) {
            let mat = &mats.list[p.mat];
            let full = mat.tex.iter().any(|t| t.uv == 1 && t.slot != TexSlot::Ao);
            match places.get(i).copied().flatten() {
                Some((group, at)) if !full && !see_through(mat) && !mat.unlit => {
                    on.push(On { group, at, d: &p.d, from: &p.from, mat: p.mat });
                    with.insert((i, k));
                }
                place => {
                    if full && place.is_some() {
                        left.add(&format!("shade on {}, whose pictures lie on two sets of UVs already", mat.name));
                    }
                    others.insert(p.mat);
                }
            }
        }
    }
    let n = mats.shaded.len();
    let one = (n > 0).then(|| format!("in the pictures of {n} mesh{}", if n == 1 { "" } else { "es" }));
    let own = if on.is_empty() {
        None
    } else {
        let shade = Shade::new(world, &on, want.tex);
        drop(on);
        let parts = made.iter_mut().enumerate().flat_map(|(i, m)| m.parts.iter_mut().enumerate().map(move |(k, p)| ((i, k), p)));
        let parts = parts.filter(|p| with.contains(&p.0)).enumerate().map(|(n, p)| (p.1, n)).collect();
        Some(shaded(shade, parts, &others, name, want, mats, assets)?)
    };
    let all: Vec<String> = one.into_iter().chain(own).collect();
    Ok(if all.is_empty() { "shade: nothing stands still here".into() } else { format!("shade: {}", all.join(", and ")) })
}

/// The light on all that stands still (the things `still`), and for every part of every mesh its number there.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn lighten(st: &Still, at: &HashMap<Id, Mat4>, (s, matt): (&Scene, &Matt), made: &[Made], mats: &Mats, (world, places): (&shade::World, &[Option<(usize, Mat4)>]), want: &Want, assets: &mut Assets, trace: &mut Trace) -> Result<Option<(Light, Vec<Vec<Option<usize>>>)>, String> {
    let mut on: Vec<On> = vec![];
    let mut numbers = vec![];
    for (m, place) in made.iter().zip(places) {
        numbers.push(m.parts.iter().map(|p| {
            let (group, at) = place.filter(|_| joins(&mats.list[p.mat]))?;
            on.push(On { group, at, d: &p.d, from: &p.from, mat: p.mat });
            Some(on.len() - 1)
        }).collect());
    }
    if on.is_empty() {
        return Ok(None);
    }
    let eye = st.s.active_camera(st.frame.round() as i32).and_then(|c| at.get(&c)).map(|m| std::array::from_fn(|k| m[k][3] as f32));
    let light = Light::new(world, &on, eye, matt, want.tex, |beams| trace(s, st.frame, beams, assets))?;
    Ok(Some((light, numbers)))
}

/// The scene in which the light is worked out: the same lamps and sky, and what stands still as the file has it, but matt and every
/// thing in its mean colour, so that light and colour can be told apart. The numbers say which colour that was.
#[allow(clippy::too_many_arguments)]
fn studio(st: &Still, things: &[Thing], shapes: &[Shape], still: &HashSet<usize>, whose: &[Whose], mats: &Mats, want: &Want, assets: &mut Assets) -> Result<(Scene, Matt), String> {
    let mut s = st.s.clone();
    for o in &mut s.objects {
        (o.phys, o.strands) = (None, vec![]);
        let lights = (o.backdrop() || !o.camera) && !o.shadow_catcher && !o.holdout;
        match &mut o.kind {
            ObjKind::Mesh(_) if !lights => o.kind = ObjKind::Empty,
            ObjKind::Camera(c) => *c = Camera { clip: c.clip, ..Camera::default() },
            _ => {}
        }
    }
    (s.physics, s.lineart, s.world.fog) = (None, vec![], None);
    (s.render.comp, s.render.shutter) = (vec![], 0.0);
    let mut all: Vec<Part> = vec![];
    for (i, t) in things.iter().enumerate().filter(|t| still.contains(&t.0)) {
        all.extend(parts(std::iter::once((i as u32, &shapes[t.shape].d, &t.mats[..], t.at)), mats));
    }
    let means = means(&all, mats, whose, want, assets)?;
    let mut matt = Matt::new();
    let mut known: HashMap<String, Id> = HashMap::new();
    for (p, [base, glow]) in all.into_iter().zip(means) {
        let own = &mats.list[p.mat];
        let solid = joins(own);
        // of black one could not tell the light on it
        let base = base.map(|c| c.clamp(0.02, 1.0));
        let key = if solid { format!("{base:?} {glow:?}") } else { format!("{}", p.mat) };
        let mat = *known.entry(key).or_insert_with(|| {
            let id = s.alloc_id();
            s.materials.push(if solid {
                let [r, g, b] = base;
                Material { base: [r, g, b, 1.0], rough: 1.0, metal: 0.0, specular: 0.0, emit: glow, emit_strength: 1.0, ..Material::new(id, &own.name) }
            } else {
                Material { id, ..own.clone() }
            });
            id
        });
        if solid {
            matt.insert((p.from[0], p.mat), [base, glow]);
        }
        let mesh = s.alloc_id();
        let name = format!("still_{}", mesh.0);
        let src = MeshSrc::Inline(Box::new(MeshData { prims: vec![p.d] }));
        s.meshes.push(Mesh { id: mesh, name: name.clone(), src, mats: vec![mat], targets: vec![], extras: Extras::new() });
        let id = s.alloc_id();
        let shadow = st.object(things[p.from[0] as usize].id).is_none_or(|o| o.shadow);
        s.objects.push(Object { kind: ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None }), shadow, ..Object::new(id, &name) });
    }
    Ok((s, matt))
}

/// What is to be said about the light, also what still needs a lamp in the game.
fn unlit(st: &Still, light: Option<&Light>, made: &[Made], mats: &Mats) -> String {
    let mut need: Vec<&str> = made.iter().flat_map(|m| &m.parts).map(|p| &mats.list[p.mat]).filter(|m| !m.unlit).map(|m| m.name.as_str()).collect();
    need.sort_unstable();
    need.dedup();
    let need = match need.len() {
        0 => "nothing needs a lamp".into(),
        n => format!("glass and what moves still need a lamp: {}{}", need[..n.min(6)].join(", "), if n > 6 { " ..." } else { "" }),
    };
    // the pictures that Kiln shows of such a scene may be brighter: there the camera measures the light
    let dark = if st.s.render.exposure_set { "" } else { "; render sets no exposure=, so it is 0 here" };
    let all = made.iter().flat_map(|m| &m.parts).any(|p| mats.list[p.mat].unlit);
    match light {
        Some(l) => format!("light: {} px, {:.0} texels a metre; {need}{dark}", l.n, l.dense),
        None if all => format!("light: in the corners of the leaves; {need}{dark}"),
        None => format!("light: nothing stands still here; {need}"),
    }
}

// ---------------------------------------------------------------- the scene at its frame

/// `s` with everything run that makes meshes or keys.
fn stand(s: &Scene, how: &How, assets: &mut Assets, left: &mut Left) -> Result<Still, Error> {
    let (s, _) = crate::code::lowered(s, assets).map_err(|e| Error::Code(e[0].to_string()))?;
    // a sea stays out, and what floats on it keeps its way
    let mut s = crate::water::aboard(s).into_owned();
    for o in s.objects.iter_mut().filter(|o| o.phys.as_ref().is_some_and(|p| p.water.is_some())) {
        left.add("water");
        let rest = o.phys.take().map(|p| Box::new(phys::Phys { water: None, ..*p }));
        o.phys = rest.filter(|p| **p != phys::Phys::default());
    }
    let falls = s.has_phys();
    if s.world.pano.as_ref().is_some_and(|p| p.photo.is_some()) {
        left.add("the photo around it");
    }
    for o in &mut s.objects {
        let p = o.phys.as_ref();
        for (on, what) in [
            (p.is_some_and(|p| p.particles.is_some()), "particles"),
            (p.is_some_and(|p| p.smoke.is_some()), "smoke"),
            (p.is_some_and(|p| p.liquid.is_some()), "liquid"),
        ] {
            if on {
                // the box that stands for it
                left.add(what);
                o.visible = false;
            }
        }
    }
    if kiln_geo::has_geo(&s) || s.objects.iter().any(|o| !o.paint.is_empty()) {
        s = crate::geo::lowered(&s, assets).0;
    }
    let Stage { s, tracks, .. } = Stage::new(&s, assets)?;
    let frame = how.frame.unwrap_or(f64::from(if falls { s.timeline.end } else { s.timeline.start }));
    let (mut live, mut raw) = (HashSet::new(), HashSet::new());
    if how.frame.is_none() && !falls {
        let turns = |p: Prop| matches!(p, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale);
        let thing = |id: Id| s.object(id).is_some_and(|o| matches!(o.kind, ObjKind::Mesh(_) | ObjKind::Empty));
        let keyed: HashSet<Id> = tracks.iter().filter(|t| turns(t.prop) && t.times.len() > 1 && thing(t.target)).map(|t| t.target).collect();
        let mut sizes: HashMap<Id, usize> = HashMap::new();
        let up: HashMap<Id, Id> = s.objects.iter().filter_map(|o| Some((o.id, o.parent?))).collect();
        let line = |id: Id| std::iter::successors(Some(id), |i| up.get(i).copied()).take(256);
        for o in &s.objects {
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            if !o.visible {
                continue;
            }
            let k = mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k));
            let k = k.filter(|k| !k.joints.is_empty() && k.joints.iter().all(|j| s.object(*j).is_some()));
            let shapes = *sizes.entry(mi.mesh).or_insert_with(|| shapes_of(&s, o, assets));
            let sea = k.is_none() && shapes >> 20 > SHAPES;
            if sea {
                left.add(&format!("the movement of {}, {} MB of shapes: that is work for a shader", o.name, n(shapes >> 20)));
            }
            if k.is_some() || (shapes > 0 && !sea) {
                raw.insert(o.id);
                live.extend(line(o.id));
                live.extend(k.into_iter().flat_map(|k| &k.joints).flat_map(|j| line(*j)));
            }
        }
        // only what moves something that is seen
        let seen: HashSet<Id> = s.objects.iter().filter(|o| o.visible && matches!(o.kind, ObjKind::Mesh(_))).flat_map(|o| line(o.id)).collect();
        live.extend(keyed.iter().filter(|i| seen.contains(i)).flat_map(|i| line(*i)));
    }
    let ix = s.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    Ok(Still { s, ix, tracks, frame, live, raw, whole: 0.0 })
}

/// Bytes of the shapes a mesh changes between.
fn shapes_of(s: &Scene, o: &Object, assets: &mut Assets) -> usize {
    let ObjKind::Mesh(mi) = &o.kind else { return 0 };
    let size = |d: &MeshData| d.prims.iter().flat_map(|p| &p.targets).map(|t| (t.positions.len() + t.normals.len()) * 12).sum();
    match s.mesh(mi.mesh).map(|m| &m.src) {
        Some(MeshSrc::Inline(d)) => size(d),
        Some(MeshSrc::Ref(r)) => assets.get(&r.file).map_or(0, |a| load::shape_bytes(a, r)),
        _ => 0,
    }
}

/// Everything that is drawn at the frame and stands still in its node, places of all objects, and the bodies that clips bend.
#[allow(clippy::type_complexity)]
fn take(st: &Still, how: &How, assets: &mut Assets, left: &mut Left) -> Result<(Vec<Shape>, Vec<Thing>, HashMap<Id, Mat4>, Vec<Id>), Error> {
    let (s, frame) = (&st.s, st.frame);
    let fps = s.timeline.fps;
    let sample = |t: &Track, f: f32| extras::sample_at(t, f, fps);
    let all = |s: &Scene| -> HashMap<Id, Mat4> {
        let h = Hier::new(s, &st.tracks, &sample);
        s.objects.iter().map(|o| (o.id, h.world(o.id, frame, &|_| None))).collect()
    };
    let last: HashMap<(Id, Prop), &Track> = st.tracks.iter().filter(|t| !t.times.is_empty()).map(|t| ((t.target, t.prop), t)).collect();
    let key = |id: Id, p: Prop| last.get(&(id, p)).map(|t| sample(t, frame as f32));
    let mut at = all(s);
    let posed = rig::has_rig(s).then(|| {
        let keyed = |id: Id| st.tracks.iter().any(|t| t.target == id);
        let now = rig::Moving { worlds: at.clone(), morph: &|id| key(id, Prop::Morph), keyed: &keyed };
        rig::lowered(s, &assets.base, &now, frame as f32, &mut Default::default()).0
    });
    if let Some(p) = &posed {
        at = all(p);
    }
    let view: &Scene = posed.as_deref().unwrap_or(s);
    let mut out = HashSet::new();
    for sel in &how.without {
        out.extend(select(s, sel).map_err(|e| Error::Ref(format!("without={sel}: {e}")))?);
    }
    let mut bones: HashMap<Id, Vec<Mat4>> = HashMap::new();
    let (mut shapes, mut things): (Vec<Shape>, Vec<Thing>) = (vec![], vec![]);
    // the same mesh from the same file is one shape, however many `mesh` lines name it: a model that was brought in twice has two
    let mut known: HashMap<String, usize> = HashMap::new();
    let same = |m: &Mesh| match &m.src {
        MeshSrc::Inline(_) => format!("{:?}", m.id),
        src => format!("{src:?} {:?}", m.extras.get("part")),
    };
    let mut live = vec![];
    for (o, own) in view.objects.iter().zip(&s.objects) {
        let on = o.shown(key(o.id, Prop::Vis).map(|v| v[0]));
        let mi = match &o.kind {
            ObjKind::Mesh(mi) if on && !out.contains(&o.id) => mi,
            ObjKind::Camera(_) => {
                left.add("cameras");
                continue;
            }
            ObjKind::Light(_) if on && !how.lights => {
                left.add("lights");
                continue;
            }
            _ => continue,
        };
        if o.backdrop() || o.shadow_catcher || o.holdout || !o.camera {
            left.add("things that only light or catch shadows");
            continue;
        }
        let mats = view.obj_mats(o);
        if mats.iter().any(|m| view.material(*m).is_some_and(|m| m.volume.is_some())) {
            left.add("fog");
            continue;
        }
        for (on, what) in [(!o.strands.is_empty(), "strands"), (mi.outline.is_some(), "outlines")] {
            if on {
                left.add(what);
            }
        }
        if st.raw.contains(&o.id) {
            live.push(o.id);
            continue;
        }
        let mesh = view.mesh(mi.mesh).ok_or_else(|| Error::Ref(format!("object {} has no mesh", o.name)))?;
        // its rig has bent it already
        let bent = !matches!(&own.kind, ObjKind::Mesh(m) if m.mesh == mi.mesh);
        let w = if bent { vec![] } else { key(o.id, Prop::Morph).unwrap_or_else(|| mi.morph.clone()) };
        let skin = mi.skin.filter(|_| !bent).and_then(|k| s.skins.iter().find(|x| x.id == k));
        let still = !bent && skin.is_none() && w.iter().all(|w| *w == 0.0);
        let (mut place, mut free) = (at[&o.id], false);
        let word = same(mesh);
        let shape = match known.get(&word).filter(|_| still) {
            Some(i) => *i,
            None => {
                let mut d = match &mesh.src {
                    MeshSrc::Ref(r) => load::mesh_data(assets, r)?,
                    MeshSrc::Prim(p) => crate::prim::build(p),
                    MeshSrc::Inline(d) => (**d).clone(),
                };
                for p in &mut d.prims {
                    tidy(p, left);
                    bend(p, &w);
                }
                unmark(&mut d, mesh);
                if let Some(k) = skin.filter(|_| d.prims.iter().any(|p| !p.joints.is_empty())) {
                    let own = match bones.entry(k.id) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => {
                            let b = load::skin_ibm(s, k, assets)?;
                            let m = k.joints.iter().zip(&b).map(|(j, b)| math::mat4_mul(at.get(j).unwrap_or(&math::IDENTITY), b));
                            e.insert(m.collect())
                        }
                    };
                    d.prims.iter_mut().for_each(|p| skinned(p, own));
                    (place, free) = (math::IDENTITY, true);
                }
                for p in &mut d.prims {
                    (p.joints, p.weights) = (vec![], vec![]);
                }
                shapes.push(Shape { had: lod::count(&d), d });
                if still {
                    known.insert(word, shapes.len() - 1);
                }
                shapes.len() - 1
            }
        };
        if shapes[shape].had > 0 {
            things.push(Thing { id: o.id, shape, mats, at: place, free });
        }
    }
    Ok((shapes, things, at, live))
}

// ---------------------------------------------------------------- bodies that move

/// The meshes of the objects `ids`, each one once.
fn bent(st: &Still, ids: &[Id], clips: &[(String, Vec<Track>)], assets: &mut Assets, left: &mut Left) -> Result<Vec<Bent>, Error> {
    let s = &st.s;
    let mut out: Vec<Bent> = vec![];
    let world = if ids.is_empty() { HashMap::new() } else { s.world_matrices() };
    for o in ids.iter().filter_map(|i| st.object(*i)) {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let Some(m) = s.mesh(mi.mesh) else { continue };
        let k = mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k));
        let mats = s.obj_mats(o);
        let same = |b: &Bent| b.mats == mats && matches!(st.object(b.of[0]).map(|x| &x.kind), Some(ObjKind::Mesh(x)) if x.mesh == mi.mesh && x.skin.is_some() == k.is_some());
        let i = match out.iter().position(same) {
            Some(i) => i,
            None => {
                let mut d = match &m.src {
                    MeshSrc::Ref(r) => load::mesh_data(assets, r)?,
                    MeshSrc::Prim(p) => crate::prim::build(p),
                    MeshSrc::Inline(d) => (**d).clone(),
                };
                d.prims.iter_mut().for_each(|p| tidy(p, left));
                unmark(&mut d, m);
                // every part says the same of its points
                let joints = k.is_some() && d.prims.iter().any(|p| !p.joints.is_empty());
                let shapes = d.prims.iter().map(|p| p.targets.len()).max().unwrap_or(0);
                let soft = d.prims.iter().flat_map(|p| &p.targets).any(|t| !t.normals.is_empty());
                for p in &mut d.prims {
                    let n = p.positions.len();
                    let have = if joints { n } else { 0 };
                    p.joints.resize(have, [0; 4]);
                    p.weights.resize(have, [1.0, 0.0, 0.0, 0.0]);
                    p.targets.resize_with(shapes, Default::default);
                    for t in &mut p.targets {
                        t.positions.resize(n, [0.0; 3]);
                        t.normals.resize(if soft { n } else { 0 }, [0.0; 3]);
                        t.tangents.clear();
                    }
                }
                out.push(Bent { of: vec![], had: lod::count(&d), d, mats, names: m.targets.clone(), at: math::IDENTITY, ibm: vec![], poses: vec![] });
                out.len() - 1
            }
        };
        let b = &mut out[i];
        let ibm = if let Some(k) = k { load::skin_ibm(s, k, assets)? } else { vec![] };
        let hold = k.and_then(|k| Some(math::mat4_mul(world.get(k.joints.first()?)?, ibm.first()?)));
        let at = hold.or(world.get(&o.id).copied()).unwrap_or(math::IDENTITY);
        let new = poses(st, o.id, &b.d, &at, k.map(|k| (k, &ibm[..])), &mi.morph, clips);
        b.poses.extend(new);
        if b.of.is_empty() {
            (b.at, b.ibm) = (at, ibm);
        }
        b.of.push(o.id);
    }
    out.retain(|b| b.had > 0);
    Ok(out)
}

/// A leaf of Kiln's trees has in the whole part of its U how much sky it sees, 64 and a step (kiln-parts `open.rs`), for Kiln's
/// own renderer. Pictures repeat, so a game shows the same without it, and half floats are too coarse that far out.
fn unmark(d: &mut MeshData, m: &Mesh) {
    let part = m.extras.get("part").and_then(|p| p.as_str()).unwrap_or("");
    if !matches!(part.split('?').next(), Some("tree" | "bush")) {
        return;
    }
    for p in &mut d.prims {
        let n = p.uv0.len();
        let mut off = vec![0.0f32; n];
        for t in p.indices.as_chunks::<3>().0.iter().filter(|t| t.iter().all(|i| (*i as usize) < n)) {
            let whole = (t.iter().map(|i| p.uv0[*i as usize][0]).sum::<f32>() / 3.0).floor();
            if (65.0..72.0).contains(&whole) {
                t.iter().for_each(|i| off[*i as usize] = whole);
            }
        }
        p.uv0.iter_mut().zip(off).for_each(|(uv, whole)| uv[0] -= whole);
    }
}

/// Point `i` where its shapes and joints put it.
fn moved(p: &PrimData, i: usize, bones: &[Mat4], shapes: &[f32]) -> [f32; 3] {
    let mut at = p.positions[i].map(f64::from);
    for (t, w) in p.targets.iter().zip(shapes).filter(|x| *x.1 != 0.0) {
        (0..3).for_each(|k| at[k] += f64::from(t.positions[i][k]) * f64::from(*w));
    }
    if let (Some(j), Some(w), false) = (p.joints.get(i), p.weights.get(i), bones.is_empty()) {
        let mut to = [0.0; 3];
        for (j, w) in j.iter().zip(w).filter(|x| *x.1 != 0.0) {
            let q = math::mat4_point(bones.get(*j as usize).unwrap_or(&math::IDENTITY), at);
            (0..3).for_each(|k| to[k] += q[k] * f64::from(*w));
        }
        at = to;
    }
    at.map(|x| x as f32)
}

/// A clip that turns every joint of a skeleton, each moment another way.
fn turned_joints(s: &Scene, k: &Skin) -> (String, Vec<Track>) {
    let one = |(i, j): (usize, &Id)| {
        let rest = math::euler_to_quat(s.object(*j)?.xf.rot.map(f64::from));
        let at = |m: usize| {
            // steps of the golden ratio lie evenly
            let by = |a: usize| (((3 * i + a + 1) * (2 * m + 1)) as f64 * 0.618_033_988_749).fract() * 2.0 - 1.0;
            math::quat_mul(rest, math::euler_to_quat(std::array::from_fn(|a| by(a) * TURN))).map(|x| x as f32)
        };
        let times = (0..=MOMENTS).map(|m| m as f32).collect();
        Some(Track { target: *j, prop: Prop::Quat, interp: Interp::Linear, times, values: (0..=MOMENTS).flat_map(at).collect() })
    };
    (String::new(), k.joints.iter().enumerate().filter_map(one).collect())
}

/// The points of a body in the moments of the clips that differ most, in some with every joint turned, and in each of its shapes
/// alone, in its own axes.
fn poses(st: &Still, id: Id, d: &MeshData, at: &Mat4, skin: Option<(&Skin, &[Mat4])>, morph: &[f32], clips: &[(String, Vec<Track>)]) -> Vec<Vec<[f32; 3]>> {
    type Moment = (Vec<Mat4>, Vec<f32>);
    let s = &st.s;
    let back = math::mat4_affine_inverse(at).unwrap_or(math::IDENTITY);
    let moments = |c: &(String, Vec<Track>)| -> Vec<Moment> {
        let sample = |t: &Track, f: f32| extras::sample_at(t, f, s.timeline.fps);
        let h = Hier::new(s, &c.1, &sample);
        let shape = c.1.iter().rfind(|t| t.target == id && t.prop == Prop::Morph && !t.times.is_empty());
        let (from, to) = span(&c.1);
        let one = |i: usize| {
            let f = from + (to - from) * i as f32 / MOMENTS as f32;
            let bone = |(j, b): (&Id, &Mat4)| math::mat4_mul(&back, &math::mat4_mul(&h.world(*j, f64::from(f), &|_| None), b));
            let bones = skin.iter().flat_map(|(k, ibm)| k.joints.iter().zip(*ibm)).map(bone).collect();
            (bones, shape.map_or_else(|| morph.to_vec(), |t| sample(t, f)))
        };
        (0..=MOMENTS).filter(|_| to >= from).map(one).collect()
    };
    let points = |m: &Moment, step: usize| -> Vec<[f32; 3]> {
        d.prims.iter().flat_map(|p| (0..p.positions.len()).step_by(step).map(|i| moved(p, i, &m.0, &m.1))).collect()
    };
    // the farthest from all that are taken is the next
    let step = (d.prims.iter().map(|p| p.positions.len()).sum::<usize>() / 300).max(1);
    let differ = |all: Vec<Moment>, most: usize| -> Vec<Moment> {
        let some: Vec<Vec<[f32; 3]>> = all.par_iter().map(|m| points(m, step)).collect();
        let mut last = points(&(vec![], vec![]), step);
        let mut far = vec![f64::MAX; all.len()];
        let mut take: Vec<Moment> = vec![];
        for _ in 0..most.min(all.len()) {
            for (f, p) in far.iter_mut().zip(&some) {
                let most = p.iter().zip(&last).map(|(a, b)| sub(*a, *b)).map(|e| dot(e, e)).fold(0.0, f64::max);
                *f = f.min(most);
            }
            let Some(i) = (0..all.len()).max_by(|a, b| far[*a].total_cmp(&far[*b])).filter(|i| far[*i] > 0.0) else { break };
            take.push(all[i].clone());
            last.clone_from(&some[i]);
        }
        take
    };
    let mut take = differ(clips.par_iter().flat_map_iter(moments).collect(), POSES);
    if let Some((k, _)) = skin {
        take.extend(differ(moments(&turned_joints(s, k)), TURNED));
    }
    // a game may call for any of its shapes
    let shapes = d.prims.first().map_or(0, |p| p.targets.len());
    take.extend((0..shapes).map(|k| (vec![], (0..shapes).map(|i| f32::from(i == k)).collect())));
    take.par_iter().map(|m| points(m, 1)).collect()
}

/// First and last key of some tracks.
fn span(tracks: &[Track]) -> (f32, f32) {
    let ends = tracks.iter().filter_map(|t| Some((*t.times.first()?, *t.times.last()?)));
    ends.fold((f32::MAX, f32::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// The meshes of the bodies as they go into the file; their sizes are in metres.
fn along(st: &Still, bent: &[Bent], first: usize, mats: &Mats) -> Vec<Made> {
    let one = |(i, b): (usize, &Bent)| {
        let parts = parts(std::iter::once(((first + i) as u32, &b.d, &b.mats[..], math::IDENTITY)), mats);
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in parts.iter().flat_map(|p| &p.d.positions) {
            reach(&mut lo, &mut hi, p.map(|x| f64::from(x) * scale(&b.at)));
        }
        let name = st.object(b.of[0]).map_or(String::new(), |o| o.name.clone());
        Made { name, parts, had: b.had, lo, hi, far: vec![], solids: vec![] }
    };
    bent.iter().enumerate().map(one).collect()
}

/// Only triangles, all with normals, and only what a game reads.
fn tidy(p: &mut PrimData, left: &mut Left) {
    if p.mode != 4 {
        left.add("lines and points");
        *p = PrimData::default();
        return;
    }
    (p.tangents, p.pivot, p.sway, p.faces) = (vec![], vec![], vec![], vec![]);
    let n = p.positions.len();
    if p.indices.is_empty() {
        p.indices = (0..n as u32).collect();
    }
    let whole = |t: &[u32; 3]| t[0] != t[1] && t[1] != t[2] && t[0] != t[2] && t.iter().all(|i| (*i as usize) < n);
    p.indices = p.indices.as_chunks::<3>().0.iter().filter(|t| whole(t)).flatten().copied().collect();
    if p.normals.len() != n {
        load::flat(p);
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> V {
    std::array::from_fn(|k| f64::from(a[k]) - f64::from(b[k]))
}

fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: V) -> Option<V> {
    let l = dot(a, a).sqrt();
    (l > 1e-30).then(|| a.map(|x| x / l))
}

/// New normals from the faces. Corners that were one before (at `was`, with the same normal) stay one.
fn turned(p: &mut PrimData, was: &[[f32; 3]]) {
    let bits = |v: [f32; 3]| v.map(|x| (x + 0.0).to_bits());
    let mut ids: HashMap<([u32; 3], [u32; 3]), u32> = HashMap::new();
    let one: Vec<u32> = (0..p.positions.len())
        .map(|i| {
            let n = ids.len() as u32;
            *ids.entry((bits(was[i]), bits(p.normals[i]))).or_insert(n)
        })
        .collect();
    let mut sum = vec![[0.0f64; 3]; ids.len()];
    for t in p.indices.as_chunks::<3>().0 {
        let q = t.map(|i| p.positions[i as usize]);
        let Some(n) = unit(cross(sub(q[1], q[0]), sub(q[2], q[0]))) else { continue };
        for c in 0..3 {
            let (a, b) = (sub(q[(c + 1) % 3], q[c]), sub(q[(c + 2) % 3], q[c]));
            let (Some(a), Some(b)) = (unit(a), unit(b)) else { continue };
            let angle = dot(a, b).clamp(-1.0, 1.0).acos();
            let s = &mut sum[one[t[c] as usize] as usize];
            *s = std::array::from_fn(|k| s[k] + n[k] * angle);
        }
    }
    for (n, i) in p.normals.iter_mut().zip(&one) {
        if let Some(v) = unit(sum[*i as usize]) {
            *n = v.map(|x| x as f32);
        }
    }
}

/// With its shape keys at `w`.
fn bend(p: &mut PrimData, w: &[f32]) {
    let targets = std::mem::take(&mut p.targets);
    if w.iter().all(|w| *w == 0.0) || targets.is_empty() {
        return;
    }
    let was = p.positions.clone();
    let mut own = true;
    for (t, k) in targets.iter().zip(w).filter(|x| *x.1 != 0.0) {
        for (a, d) in p.positions.iter_mut().zip(&t.positions) {
            *a = std::array::from_fn(|i| a[i] + d[i] * k);
        }
        own &= t.normals.len() == p.normals.len();
    }
    if !own {
        return turned(p, &was);
    }
    for (t, k) in targets.iter().zip(w).filter(|x| *x.1 != 0.0) {
        for (a, d) in p.normals.iter_mut().zip(&t.normals) {
            *a = std::array::from_fn(|i| a[i] + d[i] * k);
        }
    }
    for n in &mut p.normals {
        *n = unit(n.map(f64::from)).map_or(*n, |v| v.map(|x| x as f32));
    }
}

/// Moved by the joints it hangs on, into the world.
fn skinned(p: &mut PrimData, bones: &[Mat4]) {
    for i in 0..p.positions.len() {
        let (Some(j), Some(w)) = (p.joints.get(i), p.weights.get(i)) else { continue };
        let (at, n) = (p.positions[i].map(f64::from), p.normals[i].map(f64::from));
        let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
        for (j, w) in j.iter().zip(w).filter(|x| *x.1 != 0.0) {
            let m = bones.get(*j as usize).unwrap_or(&math::IDENTITY);
            let (q, w) = (math::mat4_point(m, at), f64::from(*w));
            for k in 0..3 {
                a[k] += q[k] * w;
                b[k] += (m[k][0] * n[0] + m[k][1] * n[1] + m[k][2] * n[2]) * w;
            }
        }
        p.positions[i] = a.map(|x| x as f32);
        p.normals[i] = unit(b).map_or(p.normals[i], |v| v.map(|x| x as f32));
    }
}

// ---------------------------------------------------------------- nodes

/// Can one see through it? A leaf cut out of its picture is not meant.
fn see_through(m: &Material) -> bool {
    let nodes = |what: &str| m.graph.as_ref().is_some_and(|g| g.out(what).is_some());
    let faint = m.base[3] < 1.0 || m.vertex_color || m.tex.iter().any(|t| t.slot == TexSlot::Base) || nodes("alpha");
    m.transmission > 0.0 || nodes("transmission") || (m.alpha == AlphaMode::Blend && faint)
}

/// Its place and turn, without its scale.
fn stiff(m: &Mat4) -> Mat4 {
    let (t, q, _) = math::mat4_decompose(m);
    math::trs_to_mat4(t, math::quat_normalize(q), [1.0; 3])
}

fn nodes(st: &Still, name: &str, how: &How, things: &[Thing], at: &HashMap<Id, Mat4>) -> Result<Vec<Node>, Error> {
    let s = &st.s;
    let node = |name: &str, at: Mat4, id: Option<Id>, of: Option<Id>| Node { of, ..Node::new(name, 0, at, id) };
    let mut out = vec![node(name, math::IDENTITY, None, None)];
    let mut own: HashMap<Id, usize> = HashMap::new();
    for (name, sel) in &how.keep {
        for id in select(s, sel).map_err(|e| Error::Ref(format!("keep={sel}: {e}")))? {
            let Some(o) = st.object(id).filter(|_| !own.contains_key(&id)) else { continue };
            let name = name.as_ref();
            if st.live.contains(&id) {
                // what moves is never part of a group
                out.push(node(name.unwrap_or(&o.name), at[&id], Some(id), Some(id)));
                own.insert(id, out.len() - 1);
                continue;
            }
            let group = name.and_then(|n| out[1..].iter().position(|x| x.name == *n && x.of.is_none()));
            let i = group.map_or(out.len(), |i| i + 1);
            if i == out.len() {
                out.push(Node { loose: true, ..node(name.unwrap_or(&o.name), stiff(&at[&id]), Some(id), None) });
            }
            own.insert(id, i);
        }
    }
    for o in &s.objects {
        let top = how.each && o.parent.is_none();
        if own.contains_key(&o.id) || !(top || st.live.contains(&o.id)) {
            continue;
        }
        let of = st.live.contains(&o.id).then_some(o.id);
        out.push(node(&o.name, if of.is_some() { at[&o.id] } else { stiff(&at[&o.id]) }, Some(o.id), of));
        own.insert(o.id, out.len() - 1);
    }
    let mut done = HashSet::new();
    for o in &s.objects {
        if let Some(i) = own.get(&o.id).filter(|i| done.insert(**i)) {
            out[*i].up = st.above(o.id).find_map(|p| own.get(&p).filter(|x| *x != i)).copied().unwrap_or(0);
        }
    }
    // what one sees through is a node of its own: engines sort that by node, and draw it after everything else
    let clear = |t: &Thing| t.mats.iter().any(|m| s.material(*m).is_some_and(see_through));
    let mut often: HashMap<(usize, &[Id]), usize> = HashMap::new();
    things.iter().filter(|t| clear(t)).for_each(|t| *often.entry((t.shape, &t.mats)).or_default() += 1);
    let panes: usize = often.values().sum();
    for (i, t) in things.iter().enumerate() {
        let n = std::iter::once(t.id).chain(st.above(t.id)).find_map(|p| own.get(&p)).copied().unwrap_or(0);
        if things.len() == 1 || panes > PANES || out[n].id == Some(t.id) || !clear(t) {
            out[n].things.push(i);
            continue;
        }
        let Some(o) = st.object(t.id) else { continue };
        let copy = often[&(t.shape, &t.mats[..])] > 1 && !t.free && out[n].of.is_none() && whole(&t.at);
        let copy = copy.then(|| vec![(t.id, math::IDENTITY)]);
        let place = if copy.is_some() { t.at } else { stiff(&at[&t.id]) };
        out.push(Node { up: n, things: vec![i], copy, clear: true, ..node(&o.name, place, Some(t.id), None) });
    }
    // a raw one is drawn by its own node
    let need: HashSet<Id> = {
        let mut need = st.raw.clone();
        for o in s.objects.iter().filter(|o| st.raw.contains(&o.id)) {
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            need.extend(mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k)).into_iter().flat_map(|k| &k.joints));
        }
        need
    };
    let mut keep: Vec<bool> = out.iter().map(|n| !n.things.is_empty() || n.of.is_some_and(|i| need.contains(&i))).collect();
    keep[0] = true;
    for i in 0..out.len() {
        let mut k = i;
        for _ in 0..out.len() {
            if !keep[i] || k == 0 {
                break;
            }
            k = out[k].up;
            keep[k] = true;
        }
    }
    let new: Vec<usize> = keep.iter().scan(0, |n, k| Some(std::mem::replace(n, *n + usize::from(*k)))).collect();
    let mut i = 0;
    out.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    for n in &mut out {
        n.up = new[n.up];
    }
    // one name, one node
    let mut had: HashSet<String> = HashSet::new();
    for n in &mut out {
        let mut k = 2;
        let first = n.name.clone();
        while !had.insert(n.name.clone()) {
            n.name = format!("{first}_{k}");
            k += 1;
        }
    }
    Ok(out)
}

/// From a thing to its node.
fn into(st: &Still, nodes: &[Node], n: usize, t: &Thing) -> Mat4 {
    let (n, up) = (&nodes[n], &nodes[nodes[n].up]);
    if let Some(own) = &n.copy {
        return own.iter().find(|x| x.0 == t.id).map_or(math::IDENTITY, |x| x.1);
    }
    if !t.free {
        if let Some(m) = n.of.and_then(|of| st.between(t.id, of)) {
            return m;
        }
        if let Some((id, of)) = n.id.zip(up.of) {
            let back = st.between(id, of).and_then(|m| math::mat4_affine_inverse(&stiff(&m)));
            if let (Some(a), Some(b)) = (back, st.between(t.id, of)) {
                return math::mat4_mul(&a, &b);
            }
        }
    }
    math::mat4_affine_inverse(&n.at).map_or(t.at, |b| math::mat4_mul(&b, &t.at))
}

/// A node with others under it gives its mesh to one of its own: what stands in for a node far away stands in for all of it.
fn bodies(nodes: &mut Vec<Node>) {
    for i in 0..nodes.len() {
        if nodes[i].things.is_empty() || nodes.iter().enumerate().all(|(k, x)| k == 0 || x.up != i) {
            continue;
        }
        let things = std::mem::take(&mut nodes[i].things);
        let n = &nodes[i];
        let id = n.of.or(n.id);
        let new = Node { things, ..Node::new(&format!("{}_body", n.name), i, n.at, id) };
        nodes.push(new);
    }
}

/// The origin goes under the middle: that of the file, or with `each` that of everything in it.
fn stand_on_zero(nodes: &mut [Node], things: &[Thing], shapes: &[Shape], each: bool) {
    let family = |i: usize, mut k: usize| {
        while k != i && k != 0 {
            k = nodes[k].up;
        }
        k == i
    };
    let tops = (0..nodes.len()).filter(|i| if each { *i > 0 && nodes[*i].up == 0 && nodes[*i].of.is_none() && nodes[*i].copy.is_none() } else { *i == 0 });
    let mut new: Vec<(usize, Mat4)> = vec![];
    for i in tops {
        let Some(back) = math::mat4_affine_inverse(&nodes[i].at) else { continue };
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for t in (0..nodes.len()).filter(|k| family(i, *k)).flat_map(|k| &nodes[k].things) {
            let m = math::mat4_mul(&back, &things[*t].at);
            for p in shapes[things[*t].shape].d.prims.iter().flat_map(|p| &p.positions) {
                reach(&mut lo, &mut hi, math::mat4_point(&m, p.map(f64::from)));
            }
        }
        if lo[0] <= hi[0] {
            let to = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]];
            new.push((i, math::mat4_mul(&nodes[i].at, &math::trs_to_mat4(to, [0.0, 0.0, 0.0, 1.0], [1.0; 3]))));
        }
    }
    for (i, at) in new {
        nodes[i].at = at;
    }
}

/// Are two places the same, a hundredth of a millimetre more or less?
fn alike(a: &Mat4, b: &Mat4) -> bool {
    (0..3).all(|i| (0..4).all(|j| (a[i][j] - b[i][j]).abs() <= 1e-5 * (1.0 + a[i][j].abs())))
}

/// Do a place, a turn and a scale say all of it? Not of what is turned in a parent of another scale.
fn whole(m: &Mat4) -> bool {
    let (p, q, s) = math::mat4_decompose(m);
    alike(m, &math::trs_to_mat4(p, math::quat_normalize(q), s))
}

/// Many copies of something big in one node become nodes of their own that share its mesh: when joining them would add more
/// than `most` triangles. First what stands under one parent, as one thing, like the pot, the earth and the leaves of a
/// plant; then every thing by itself.
fn copies(st: &Still, nodes: &mut Vec<Node>, things: &[Thing], shapes: &[Shape], at: &HashMap<Id, Mat4>, most: usize) {
    let mut names: HashSet<String> = nodes.iter().map(|x| x.name.clone()).collect();
    for n in 0..nodes.len() {
        for family in [true, false] {
            // whose axes, and the things with their places in them
            let mut units: BTreeMap<Id, Vec<(usize, Mat4)>> = BTreeMap::new();
            for t in &nodes[n].things {
                let x = &things[*t];
                if !family {
                    units.insert(x.id, vec![(*t, math::IDENTITY)]);
                } else if let Some(p) = st.object(x.id).and_then(|o| o.parent).filter(|p| !x.free && nodes[n].id != Some(*p)) {
                    let m = st.between(x.id, p).unwrap_or(math::IDENTITY);
                    if alike(&math::mat4_mul(&at[&p], &m), &x.at) {
                        units.entry(p).or_default().push((*t, m));
                    }
                }
            }
            let mut gone: HashSet<usize> = HashSet::new();
            let mut same: BTreeMap<Vec<i64>, Vec<Id>> = BTreeMap::new();
            for (id, of) in units.iter().filter(|u| !family || u.1.len() > 1) {
                let mut key = vec![];
                of.iter().for_each(|(t, m)| said(&mut key, &things[*t], m));
                same.entry(key).or_default().push(*id);
            }
            for ids in same.into_values() {
                let tris: usize = units[&ids[0]].iter().map(|x| shapes[things[x.0].shape].had).sum();
                if (ids.len() - 1) * tris <= most {
                    continue;
                }
                for id in ids {
                    let of = &units[&id];
                    let first = &things[of[0].0];
                    let world = if family { at[&id] } else { first.at };
                    if !whole(&into(st, nodes, n, &Thing { id, shape: 0, mats: vec![], at: world, free: first.free })) {
                        continue;
                    }
                    gone.extend(of.iter().map(|x| x.0));
                    let name = st.object(id).map_or("copy".into(), |o| o.name.clone());
                    let name = if names.contains(&name) { format!("{name}_{}", nodes.len()) } else { name };
                    names.insert(name.clone());
                    let copy = Some(of.iter().map(|(t, m)| (things[*t].id, *m)).collect());
                    nodes.push(Node { copy, things: of.iter().map(|x| x.0).collect(), ..Node::new(&name, n, world, Some(id)) });
                }
            }
            nodes[n].things.retain(|t| !gone.contains(t));
        }
    }
}

/// What tells a thing in a mesh from another one: its shape, its materials, where it stands.
fn said(key: &mut Vec<i64>, t: &Thing, m: &Mat4) {
    key.push(t.shape as i64);
    key.push(t.mats.len() as i64);
    key.extend(t.mats.iter().map(|m| m.0 as i64));
    key.extend(m[..3].iter().flatten().map(|x| (x * 1e5).round() as i64));
}

/// Copies under one node become one node that stands at many places: one draw call for all of them. In squares, `wide` metres
/// each (0 = not), every square has its own, so that a game still draws only what is in view.
fn listed(st: &Still, nodes: &mut Vec<Node>, wide: f64) {
    let mut same: BTreeMap<(usize, usize, [i32; 2]), Vec<usize>> = BTreeMap::new();
    for (i, x) in nodes.iter().enumerate().filter(|x| x.1.copy.is_some() && !x.1.clear) {
        let cell = [0, 1].map(|k| if wide > 0.0 { (x.at[k][3] / wide).floor() as i32 } else { 0 });
        if let Some(m) = x.made {
            same.entry((x.up, m, cell)).or_default().push(i);
        }
    }
    let mut keep = vec![true; nodes.len()];
    for of in same.into_values().filter(|of| of.len() > 1) {
        let places = of.iter().map(|i| within(st, nodes, *i)).collect();
        of[1..].iter().for_each(|i| keep[*i] = false);
        let at = nodes[nodes[of[0]].up].at;
        let first = &mut nodes[of[0]];
        (first.places, first.at, first.id) = (places, at, None);
    }
    // nothing hangs on a copy, so only the numbers of the others move
    let new: Vec<usize> = keep.iter().scan(0, |n, k| Some(std::mem::replace(n, *n + usize::from(*k)))).collect();
    let mut k = keep.iter();
    nodes.retain(|_| k.next() == Some(&true));
    nodes.iter_mut().for_each(|x| x.up = new[x.up]);
}

// ---------------------------------------------------------------- triangles

fn scale(m: &Mat4) -> f64 {
    (0..3).map(|j| (0..3).map(|i| m[i][j] * m[i][j]).sum::<f64>().sqrt()).fold(0.0, f64::max)
}

fn reach(lo: &mut V, hi: &mut V, p: V) {
    for k in 0..3 {
        lo[k] = lo[k].min(p[k]);
        hi[k] = hi[k].max(p[k]);
    }
}

fn wide(lo: V, hi: V) -> f64 {
    (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max)
}

/// Places on pictures and colours that no material reads: they would only hold back triangles that may go.
fn unread(things: &[Thing], shapes: &mut [Shape], bent: &mut [Bent], mats: &Mats) {
    let mut own: Vec<Vec<&[Id]>> = vec![vec![]; shapes.len()];
    things.iter().for_each(|t| own[t.shape].push(&t.mats));
    let one = |d: &mut MeshData, own: &[&[Id]]| {
        for (i, p) in d.prims.iter_mut().enumerate() {
            let uses = own.iter().map(|m| mats.of[&m.get(i).or(m.last()).copied()].0);
            let (sets, colors): (Vec<&Vec<u32>>, Vec<bool>) = uses.map(|k| (&mats.sets[k], mats.list[k].vertex_color)).unzip();
            let read = |set: usize| sets.iter().any(|s| s.contains(&(set as u32)));
            for (set, uv) in [&mut p.uv0, &mut p.uv1].into_iter().chain(&mut p.uv_extra).enumerate() {
                if !read(set) {
                    uv.clear();
                }
            }
            while p.uv_extra.last().is_some_and(|u| u.is_empty()) {
                p.uv_extra.pop();
            }
            if !colors.contains(&true) {
                p.colors.clear();
            }
        }
    };
    shapes.iter_mut().zip(&own).for_each(|(s, own)| one(&mut s.d, own));
    bent.iter_mut().for_each(|b| one(&mut b.d, &[&b.mats]));
}

/// Fewer triangles: as far as nobody sees it, and on to `tris` where that is asked for.
fn fewer(st: &Still, nodes: &[Node], things: &[Thing], shapes: &mut [Shape], bent: &mut [Bent], tris: usize) -> f64 {
    // how far each shape may be off, in its own metres
    let mut err = vec![f64::MAX; shapes.len()];
    let mut uses = vec![0usize; shapes.len()];
    for n in nodes {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for t in &n.things {
            for p in shapes[things[*t].shape].d.prims.iter().flat_map(|p| &p.positions) {
                reach(&mut lo, &mut hi, math::mat4_point(&things[*t].at, p.map(f64::from)));
            }
        }
        for t in &n.things {
            let t = &things[*t];
            uses[t.shape] += 1;
            err[t.shape] = err[t.shape].min(OFF / SHARP * near(wide(lo, hi), st.whole) / scale(&t.at).max(1e-9));
        }
    }
    err.extend(bent.iter().map(|b| OFF / SHARP * nearest(st.whole) / scale(&b.at).max(1e-9)));
    uses.extend(bent.iter().map(|b| b.of.len()));
    let had: Vec<usize> = shapes.iter().map(|s| s.had).chain(bent.iter().map(|b| b.had)).collect();
    let mut k = 1.0;
    // small loose pieces (letters, leaves) go in a crowd while they are under a pixel and a half; for `tris` larger ones only once
    // the surfaces are off by as much as that
    let thin = |e: f64, k: f64| (e * (k / 6.0).max(1.0)) as f32;
    let less: Vec<Option<MeshData>> = {
        let works = shapes.par_iter().map(|s| lod::fits(&s.d).then(|| lod::Work::new(&s.d)));
        let more = bent.par_iter_mut().map(|Bent { d, poses, .. }| Some(lod::Work::posed(d, std::mem::take(poses))));
        let mut works: Vec<Option<lod::Work>> = works.chain(more).collect();
        loop {
            works.par_iter_mut().zip(&err).for_each(|(w, e)| {
                if let Some(w) = w {
                    w.to((e * k) as f32);
                }
            });
            let left = |(w, e): (&Option<lod::Work>, &f64)| w.as_ref().map(|w| w.left(thin(*e, k)));
            let now: Vec<Option<usize>> = if tris > 0 { works.par_iter().zip(&err).map(left).collect() } else { vec![] };
            let n: usize = now.iter().zip(&had).zip(&uses).map(|((n, had), u)| u * n.unwrap_or(*had)).sum();
            if n <= tris || k > 1e4 {
                break;
            }
            // from here on it shows
            if k == 1.0 {
                works.iter_mut().flatten().for_each(|w| w.hold_edges(EDGE as f32));
            }
            k *= 1.19;
        }
        works.par_iter().zip(&err).map(|(w, e)| w.as_ref().map(|w| w.mesh(thin(*e, k)))).collect()
    };
    for (d, new) in shapes.iter_mut().map(|s| &mut s.d).chain(bent.iter_mut().map(|b| &mut b.d)).zip(less) {
        if let Some(new) = new {
            *d = new;
        }
    }
    k
}

/// How wide it is on the ground, metres.
fn across(m: &Made) -> f64 {
    (m.hi[0] - m.lo[0]).max(m.hi[1] - m.lo[1])
}

/// The square of a triangle, `wide` metres each.
fn square(d: &PrimData, t: &[u32; 3], wide: f64) -> (i32, i32) {
    let mid = |k: usize| t.iter().map(|v| f64::from(d.positions[*v as usize][k])).sum::<f64>() / 3.0;
    ((mid(0) / wide).floor() as i32, (mid(1) / wide).floor() as i32)
}

/// The share of its triangles in the fullest square.
fn fullest(m: &Made, wide: f64) -> f64 {
    let mut on: HashMap<(i32, i32), usize> = HashMap::new();
    let all = m.parts.iter().flat_map(|p| p.d.indices.as_chunks::<3>().0.iter().map(|t| square(&p.d, t, wide)));
    all.for_each(|c| *on.entry(c).or_default() += 1);
    let n: usize = on.values().sum();
    on.into_values().max().unwrap_or(0) as f64 / n.max(1) as f64
}

/// Cuts what stands still into squares, `wide` metres each (0 = not): a game draws those in view, and far ones with fewer
/// triangles. The first `still` meshes stand still; returns how many do now.
fn squares(nodes: &mut Vec<Node>, made: &mut Vec<Made>, still: usize, wide: f64) -> usize {
    type Cell = (i32, i32);
    let mut new: Vec<Made> = vec![];
    for i in 0..nodes.len() {
        let Some(m) = nodes[i].made.filter(|_| wide > 0.0 && nodes[i].copy.is_none()) else { continue };
        let moves = std::iter::successors(Some(i), |k| (*k > 0).then(|| nodes[*k].up)).any(|k| nodes[k].of.is_some());
        if moves || across(&made[m]) <= wide * 1.5 || nodes.iter().filter(|n| n.made == Some(m)).count() > 1 {
            continue;
        }
        let mut cells: BTreeMap<Cell, Vec<Part>> = BTreeMap::new();
        // a thing belongs to the square with most of its triangles
        let mut on: HashMap<usize, BTreeMap<Cell, usize>> = HashMap::new();
        for p in std::mem::take(&mut made[m].parts) {
            let mut by: BTreeMap<Cell, Vec<u32>> = BTreeMap::new();
            for (t, c) in p.d.indices.as_chunks::<3>().0.iter().enumerate() {
                let cell = square(&p.d, c, wide);
                by.entry(cell).or_default().push(t as u32);
                *on.entry(p.from[t] as usize).or_default().entry(cell).or_default() += 1;
            }
            for (cell, tris) in by {
                cells.entry(cell).or_default().push(some(&p, &tris));
            }
        }
        let home = |t: &usize| on.get(t).and_then(|c| c.iter().max_by_key(|c| c.1)).map(|c| *c.0);
        let things = std::mem::take(&mut nodes[i].things);
        let mut had = made[m].had;
        nodes[i].made = None;
        for (cell, parts) in cells {
            let mut name = format!("{}_{}_{}", nodes[i].name, cell.0, cell.1);
            while nodes.iter().any(|n| n.name == name) {
                name.push('_');
            }
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            parts.iter().flat_map(|p| &p.d.positions).for_each(|p| reach(&mut lo, &mut hi, p.map(f64::from)));
            // the first one takes the place of the whole
            let first = had > 0;
            let one = Made { name: name.clone(), parts, had: std::mem::take(&mut had), lo, hi, far: vec![], solids: vec![] };
            let k = if first { m } else { still + new.len() };
            if first {
                made[m] = one;
            } else {
                new.push(one);
            }
            let things = things.iter().copied().filter(|t| home(t) == Some(cell)).collect();
            nodes.push(Node { cut: true, things, made: Some(k), ..Node::new(&name, i, nodes[i].at, None) });
        }
    }
    let n = new.len();
    made.splice(still..still, new);
    still + n
}

/// Some triangles of a part, as one of its own.
fn some(p: &Part, tris: &[u32]) -> Part {
    let all = p.d.indices.as_chunks::<3>().0;
    let mut new: HashMap<u32, u32> = HashMap::new();
    let mut of = vec![];
    let mut to = |v: u32| {
        *new.entry(v).or_insert_with(|| {
            of.push(v);
            of.len() as u32 - 1
        })
    };
    let indices = tris.iter().flat_map(|t| all[*t as usize]).map(&mut to).collect();
    Part { mat: p.mat, d: PrimData { indices, ..lod::picked(&p.d, &of) }, from: tris.iter().map(|t| p.from[*t as usize]).collect() }
}

/// Triangles in the order in which the corners a card has just worked out are used again (Sander, Nehab and Barczak 2007,
/// "Fast triangle reordering for vertex locality"), and corners in the order they are first needed. `with` follows the
/// triangles.
pub(crate) fn order(p: &mut PrimData, with: Option<&mut Vec<u32>>) {
    const HOLDS: i64 = 16;
    let tris = p.indices.as_chunks::<3>().0.to_vec();
    let n = p.positions.len();
    let mut live = vec![0u32; n];
    tris.iter().flatten().for_each(|v| live[*v as usize] += 1);
    let mut first = vec![0u32; n + 1];
    for v in 0..n {
        first[v + 1] = first[v] + live[v];
    }
    let mut next = first.clone();
    let mut of = vec![0u32; tris.len() * 3];
    for (t, c) in tris.iter().enumerate() {
        for v in c {
            of[next[*v as usize] as usize] = t as u32;
            next[*v as usize] += 1;
        }
    }
    let mut when = vec![0i64; n];
    let (mut now, mut from) = (HOLDS + 1, 0);
    let mut done = vec![false; tris.len()];
    let mut sorted: Vec<u32> = Vec::with_capacity(tris.len());
    let mut back: Vec<u32> = vec![];
    let mut near: Vec<u32> = vec![];
    let mut fan = (n > 0).then_some(0usize);
    while let Some(f) = fan {
        near.clear();
        for t in &of[first[f] as usize..first[f + 1] as usize] {
            if std::mem::replace(&mut done[*t as usize], true) {
                continue;
            }
            sorted.push(*t);
            for v in tris[*t as usize] {
                back.push(v);
                near.push(v);
                live[v as usize] -= 1;
                if now - when[v as usize] > HOLDS {
                    when[v as usize] = now;
                    now += 1;
                }
            }
        }
        let good = |v: &u32| {
            let i = *v as usize;
            let age = now - when[i];
            if age + 2 * i64::from(live[i]) <= HOLDS { age } else { 0 }
        };
        fan = near.iter().filter(|v| live[**v as usize] > 0).max_by_key(|v| good(v)).map(|v| *v as usize);
        while fan.is_none() {
            let Some(v) = back.pop() else { break };
            fan = (live[v as usize] > 0).then_some(v as usize);
        }
        while fan.is_none() && from < n {
            fan = (live[from] > 0).then_some(from);
            from += 1;
        }
    }
    if let Some(w) = with {
        *w = sorted.iter().map(|t| w[*t as usize]).collect();
    }
    let mut new = vec![u32::MAX; n];
    let mut keep: Vec<u32> = Vec::with_capacity(n);
    p.indices.clear();
    for v in sorted.iter().flat_map(|t| tris[*t as usize]) {
        if new[v as usize] == u32::MAX {
            new[v as usize] = keep.len() as u32;
            keep.push(v);
        }
        p.indices.push(new[v as usize]);
    }
    lod::pick(p, &keep);
}

/// The same with fewer triangles, each time half as many or less, each for as far away as a pixel is what it is off.
fn levels(m: &mut Made, n: usize, whole: f64) {
    let first = MeshData { prims: m.parts.iter().map(|p| p.d.clone()).collect() };
    if n == 0 || !lod::fits(&first) {
        return;
    }
    let size = wide(m.lo, m.hi);
    let mut had = lod::count(&first);
    let mut w = lod::Work::new(&first);
    let mut err = OFF / SHARP * near(size, whole);
    for _ in 0..n {
        // equal things lose their corners all at once: the next one goes on from what is left
        while w.left((err * 0.5) as f32) > had / 2 && err < size * 0.1 {
            err *= 1.19;
            w.to(err as f32);
        }
        let d = w.mesh((err * 0.5) as f32);
        let now = lod::count(&d);
        if now * 10 > had * 9 || now == 0 {
            break;
        }
        had = now;
        m.far.push(Far { d, from: err * SHARP, mat: None });
    }
}

/// Flat pictures for all that stands still and is a thing (what is wider than [`SQUARE`] is a place): from where on a texel of them is
/// a pixel. Says on how wide a sheet they lie, or why there are none.
fn cards(nodes: &[Node], made: &mut [Made], still: usize, mats: &mut Mats, want: &Want, assets: &mut Assets) -> Result<Result<String, String>, Error> {
    let moves = |i: usize| std::iter::successors(Some(i), |k| (*k > 0).then(|| nodes[*k].up)).any(|k| nodes[k].of.is_some());
    // how large each is shown at most; a square of a place is none, nor what one sees through
    let mut size: Vec<Option<f64>> = vec![Some(0.0); still];
    for (i, x) in nodes.iter().enumerate() {
        let Some(s) = x.made.and_then(|m| size.get_mut(m)) else { continue };
        *s = s.filter(|_| !x.cut && !x.clear && !moves(i)).map(|s| s.max(largest(x)));
    }
    let fits = |i: &usize| {
        let m = &made[*i];
        let tris = m.parts.iter().map(|p| p.d.indices.len() / 3).sum::<usize>();
        size[*i].is_some_and(|s| s > 0.0) && tris >= flat::FEW && across(m) <= SQUARE && !m.parts.iter().any(|p| see_through(&mats.list[p.mat]))
    };
    let of: Vec<usize> = (0..still).filter(fits).collect();
    // one material is all a flat picture has: lit by lamps, it would show painted light twice
    let half = |i: &usize| {
        let unlit = made[*i].parts.iter().filter(|p| mats.list[p.mat].unlit).count();
        want.bake == Some(Paint::Light) && unlit > 0 && unlit < made[*i].parts.len()
    };
    let (halves, of): (Vec<usize>, Vec<usize>) = of.into_iter().partition(half);
    let halves = match halves.len() {
        0 => String::new(),
        k => format!("{} with painted light on a part only: a flat picture would show it twice", n(k)),
    };
    if of.is_empty() && !halves.is_empty() {
        return Ok(Err(format!("nothing here gets flat pictures: {halves}")));
    }
    if of.is_empty() {
        let few = flat::FEW;
        let not = format!("fewer than {few} triangles, moves, is a square of cell= or wider than {SQUARE} m");
        return Ok(Err(format!("nothing here gets flat pictures: not what has {not}, nor what one sees through")));
    }
    let bodies: Vec<flat::Body> = of.iter().map(|i| flat::Body::new(&made[*i].parts, made[*i].lo, made[*i].hi, want.bake == Some(Paint::Shade))).collect();
    let Some((all, wide)) = flat::cards(&bodies, mats, want, assets).map_err(Error::Ref)? else {
        return Ok(Err(format!("{} things are too many for one picture of {} px: a larger tex=", n(of.len()), want.tex)));
    };
    for (i, c) in of.iter().zip(all) {
        let from = c.texel * SHARP * size[*i].unwrap_or(1.0);
        made[*i].far.retain(|f| f.from < from);
        made[*i].far.push(Far { d: MeshData { prims: vec![c.d] }, from, mat: Some(c.mat) });
    }
    let s = if of.len() == 1 { "" } else { "s" };
    let but = if halves.is_empty() { halves } else { format!("; none for {halves}") };
    Ok(Ok(format!("{} thing{s} as flat pictures on {wide} px{but}", n(of.len()))))
}

// ---------------------------------------------------------------- materials

/// The materials of the file, equal ones once.
#[derive(Default)]
pub(crate) struct Mats {
    pub list: Vec<Material>,
    /// UV sets of the mesh its pictures use, in the order it has them.
    pub sets: Vec<Vec<u32>>,
    of: HashMap<Option<Id>, (usize, Option<TexXf>)>,
    keys: HashMap<String, usize>,
    /// Those that have shade in their pictures already.
    pub shaded: HashSet<usize>,
}

impl Mats {
    /// Its number, and how its pictures lie on the UVs where that goes into the mesh.
    fn get(&mut self, s: &Scene, id: Option<Id>, left: &mut Left) -> (usize, Option<TexXf>) {
        if let Some(m) = self.of.get(&id) {
            return *m;
        }
        let mut m = id.and_then(|i| s.material(i)).cloned().unwrap_or_else(|| Material::new(Id(0), "plain"));
        let plain = Material::new(Id(0), "");
        for (on, what) in [
            (m.bevel != 0.0, "bevel"),
            (m.vary != 0.0, "vary"),
            (m.subsurface != 0.0, "subsurface"),
            (m.clear_shadow, "clear_shadow"),
            (m.toon.is_some(), "toon shading"),
            (m.layers.is_some(), "sheen, thin film and other layers"),
        ] {
            if on {
                left.add(what);
            }
        }
        (m.bevel, m.vary, m.subsurface, m.clear_shadow, m.rim) = (0.0, 0.0, 0.0, false, 0.0);
        (m.subsurface_radius, m.subsurface_anisotropy, m.relief) = (plain.subsurface_radius, 0.0, plain.relief);
        m.tex.retain(|t| t.slot != TexSlot::Height);
        m.extras.clear();
        m.layers = None;
        // the same place for all its pictures goes into the UVs, and so do pictures that differ in nothing else
        let xf = m.tex.first().and_then(|t| t.xf).filter(|x| m.graph.is_none() && m.tex.iter().all(|t| t.xf == Some(*x)));
        if xf.is_some() {
            m.tex.iter_mut().for_each(|t| t.xf = None);
        }
        // the sets move together to the front; a graph always means the first, and so does brushed metal
        let first = m.graph.is_some() || brushed(&m);
        let mut sets: Vec<u32> = m.tex.iter().map(|t| t.uv).chain(first.then_some(0)).collect();
        sets.sort_unstable();
        sets.dedup();
        m.tex.iter_mut().for_each(|t| t.uv = sets.iter().position(|s| *s == t.uv).unwrap_or(0) as u32);
        if sets.len() > 2 {
            left.add("third sets of UVs");
            m.tex.retain(|t| t.uv < 2);
            sets.truncate(2);
        }
        let name = std::mem::take(&mut m.name);
        m.id = Id(0);
        // from another UV set: another mesh, the same material
        let key = serde_json::to_string(&m).unwrap_or_default();
        let i = *self.keys.entry(format!("{key} {sets:?}")).or_insert_with(|| {
            m.name = name;
            self.list.push(m);
            self.sets.push(sets);
            self.list.len() - 1
        });
        self.of.insert(id, (i, xf));
        (i, xf)
    }
}

/// A file holds no colour brighter than white, in no material and at no corner: what a corner has over goes to its material.
fn no_brighter(made: &mut [Made], mats: &mut Mats, left: &mut Left) {
    let mut top: Vec<Option<[f32; 3]>> = vec![None; mats.list.len()];
    for p in made.iter().flat_map(|m| &m.parts) {
        let t = top[p.mat].get_or_insert([1.0; 3]);
        p.d.colors.iter().for_each(|c| (0..3).for_each(|k| t[k] = t[k].max(c[k])));
    }
    let mut by = vec![[1.0; 3]; mats.list.len()];
    for ((m, t), by) in mats.list.iter_mut().zip(top).zip(&mut by) {
        let Some(t) = t else { continue };
        let was = m.base;
        (0..3).for_each(|k| m.base[k] = (was[k] * t[k]).clamp(0.0, 1.0));
        *by = std::array::from_fn(|k| if m.base[k] > 0.0 { was[k] / m.base[k] } else { 1.0 });
        if (0..3).any(|k| was[k] * t[k] > 1.001) {
            left.add("colours brighter than white");
        }
    }
    for p in made.iter_mut().flat_map(|m| &mut m.parts) {
        for c in &mut p.d.colors {
            *c = std::array::from_fn(|k| (c[k] * by[p.mat].get(k).unwrap_or(&1.0)).clamp(0.0, 1.0));
        }
    }
}

// ---------------------------------------------------------------- one mesh per node

/// How the normals of a mesh turn with it, and whether it is mirrored.
fn turns(m: &Mat4) -> ([[f64; 3]; 3], bool) {
    let c = |i: usize, j: usize| {
        let (a, b, c, d) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        m[a][c] * m[b][d] - m[a][d] * m[b][c]
    };
    let mut n: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| c(i, j)));
    let flip = (0..3).map(|j| m[0][j] * n[0][j]).sum::<f64>() < 0.0;
    if flip {
        n = n.map(|r| r.map(|x| -x));
    }
    (n, flip)
}

#[derive(Default)]
struct Grow {
    d: PrimData,
    from: Vec<u32>,
    had: HashMap<[u32; 15], u32>,
}

impl Grow {
    /// `p` of the thing `of`, moved by `m`.
    fn add(&mut self, p: &PrimData, of: u32, m: &Mat4, xf: Option<TexXf>, sets: &[u32], color: bool) {
        let (turn, flip) = turns(m);
        let mut new = vec![u32::MAX; p.positions.len()];
        let uv = |set: Option<&u32>, i: usize| {
            let Some(set) = set else { return [0.0; 2] };
            let u = match set {
                0 => p.uv0.get(i),
                1 => p.uv1.get(i),
                k => p.uv_extra.get(*k as usize - 2).and_then(|u| u.get(i)),
            };
            let [u, v] = u.copied().unwrap_or_default();
            xf.map_or([u, v], |x| x.at([u, v]))
        };
        for t in p.indices.as_chunks::<3>().0 {
            let mut to = t.map(|i| {
                let i = i as usize;
                if new[i] == u32::MAX {
                    let at = math::mat4_point(m, p.positions[i].map(f64::from)).map(|x| x as f32 + 0.0);
                    let n = p.normals[i].map(f64::from);
                    let n = unit(turn.map(|r| dot(r, n))).unwrap_or([0.0, 0.0, 1.0]).map(|x| x as f32 + 0.0);
                    let (a, b) = (uv(sets.first(), i), uv(sets.get(1), i));
                    let c = if color { p.colors.get(i).copied().unwrap_or([1.0; 4]) } else { [0.0; 4] };
                    let mut key = [0u32; 15];
                    for (k, v) in key.iter_mut().zip(at.iter().chain(&n).chain(&a).chain(&b).chain(&c)) {
                        *k = v.to_bits();
                    }
                    key[14] = lod::held(p, i);
                    let d = &mut self.d;
                    new[i] = *self.had.entry(key).or_insert_with(|| {
                        d.positions.push(at);
                        d.normals.push(n);
                        if !sets.is_empty() {
                            d.uv0.push(a);
                        }
                        if sets.len() > 1 {
                            d.uv1.push(b);
                        }
                        if color {
                            d.colors.push(c);
                        }
                        if !p.joints.is_empty() {
                            d.joints.push(p.joints[i]);
                            d.weights.push(p.weights[i]);
                        }
                        d.targets.resize_with(p.targets.len(), Default::default);
                        for (a, b) in d.targets.iter_mut().zip(&p.targets) {
                            a.positions.push(b.positions[i]);
                            a.normals.extend(b.normals.get(i));
                        }
                        d.positions.len() as u32 - 1
                    });
                }
                new[i]
            });
            if to[0] == to[1] || to[1] == to[2] || to[0] == to[2] {
                continue;
            }
            if flip {
                to.swap(1, 2);
            }
            self.d.indices.extend(to);
            self.from.push(of);
        }
    }
}

/// Meshes with the materials of their primitives, each moved by a matrix: all triangles of one material in one part.
fn parts<'a>(all: impl Iterator<Item = (u32, &'a MeshData, &'a [Id], Mat4)>, mats: &Mats) -> Vec<Part> {
    let mut parts: BTreeMap<usize, Grow> = BTreeMap::new();
    for (of, d, own, m) in all {
        for (i, p) in d.prims.iter().enumerate() {
            let (k, xf) = mats.of[&own.get(i).or(own.last()).copied()];
            parts.entry(k).or_default().add(p, of, &m, xf, &mats.sets[k], mats.list[k].vertex_color);
        }
    }
    parts.into_iter().filter(|p| !p.1.d.indices.is_empty()).map(|(mat, g)| Part { mat, d: g.d, from: g.from }).collect()
}

/// The meshes of all nodes; equal ones once, but with `own` only where clips move them.
fn join(st: &Still, nodes: &mut [Node], things: &[Thing], shapes: &[Shape], mats: &Mats, own: bool) -> Vec<Made> {
    let mut out: Vec<Made> = vec![];
    let moves = by_clips(nodes);
    let mut known: HashMap<Vec<i64>, usize> = HashMap::new();
    let mut jobs: Vec<Vec<(u32, Mat4)>> = vec![];
    for i in (0..nodes.len()).filter(|i| !nodes[*i].things.is_empty()).collect::<Vec<_>>() {
        let list: Vec<(u32, Mat4)> = nodes[i].things.iter().map(|t| (*t as u32, into(st, nodes, i, &things[*t]))).collect();
        let mut key = vec![];
        list.iter().for_each(|(t, m)| said(&mut key, &things[*t as usize], m));
        if own && !moves[i] {
            key.push(i as i64);
        }
        let name = nodes[i].name.clone();
        nodes[i].made = Some(*known.entry(key).or_insert_with(|| {
            jobs.push(list);
            out.push(Made { name, parts: vec![], had: 0, lo: [f64::MAX; 3], hi: [f64::MIN; 3], far: vec![], solids: vec![] });
            out.len() - 1
        }));
    }
    out.par_iter_mut().zip(&jobs).for_each(|(made, job)| {
        let of = |t: &u32| (&things[*t as usize], &shapes[things[*t as usize].shape]);
        made.had = job.iter().map(|(t, _)| of(t).1.had).sum();
        made.parts = parts(job.iter().map(|(t, m)| (*t, &of(t).1.d, &of(t).0.mats[..], *m)), mats);
        for p in made.parts.iter().flat_map(|p| &p.d.positions) {
            reach(&mut made.lo, &mut made.hi, p.map(f64::from));
        }
    });
    out
}

// ---------------------------------------------------------------- shapes to bump into

type Boxed = (V, math::Quat, V);

fn corners(b: &Boxed) -> [V; 8] {
    let r = math::quat_to_mat3(b.1);
    std::array::from_fn(|i| {
        let c: V = std::array::from_fn(|k| if i >> k & 1 == 0 { -b.2[k] } else { b.2[k] });
        std::array::from_fn(|k| b.0[k] + dot(r[k], c))
    })
}

/// Is `p` in `b`, a millimetre more or less?
fn inside(b: &Boxed, p: V) -> bool {
    let r = math::quat_to_mat3(b.1);
    (0..3).all(|k| (0..3).map(|i| r[i][k] * (p[i] - b.0[i])).sum::<f64>().abs() <= b.2[k] + 1e-3)
}

fn round(all: &[&Boxed]) -> Boxed {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    all.iter().flat_map(|b| corners(b)).for_each(|c| reach(&mut lo, &mut hi, c));
    let half = |k: usize| (hi[k] - lo[k]) / 2.0;
    (std::array::from_fn(|k| lo[k] + half(k)), [0.0, 0.0, 0.0, 1.0], std::array::from_fn(half))
}

/// A box round every part that is not inside another one.
fn boxes(st: &Still, nodes: &[Node], n: usize, things: &[Thing], shapes: &[Shape]) -> Vec<Hard> {
    let mut all: Vec<Boxed> = vec![];
    for t in &nodes[n].things {
        let t = &things[*t];
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in shapes[t.shape].d.prims.iter().flat_map(|p| &p.positions) {
            reach(&mut lo, &mut hi, p.map(f64::from));
        }
        if lo[0] > hi[0] {
            continue;
        }
        let m = into(st, nodes, n, t);
        let (_, q, s) = math::mat4_decompose(&m);
        let mid = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
        // nothing is thinner than a centimetre: what is falls through floors
        let half = std::array::from_fn(|k| ((hi[k] - lo[k]) / 2.0 * s[k].abs()).max(0.005));
        all.push((math::mat4_point(&m, mid), math::quat_normalize(q), half));
    }
    let size = |b: &Boxed| b.2[0] * b.2[1] * b.2[2];
    all.sort_by(|a, b| size(b).total_cmp(&size(a)));
    let mut keep: Vec<Boxed> = vec![];
    for b in all {
        if !keep.iter().any(|k| corners(&b).iter().all(|c| inside(k, *c))) {
            keep.push(b);
        }
    }
    if keep.len() > 400 {
        keep = vec![round(&keep.iter().collect::<Vec<_>>())];
    }
    while keep.len() > BOXES {
        // the two that lose the least when they become one
        let mut best = (f64::MAX, 0, 1);
        for a in 0..keep.len() {
            for b in a + 1..keep.len() {
                let more = size(&round(&[&keep[a], &keep[b]])) - size(&keep[a]) - size(&keep[b]);
                if more < best.0 {
                    best = (more, a, b);
                }
            }
        }
        let one = round(&[&keep[best.1], &keep[best.2]]);
        keep.remove(best.2);
        keep[best.1] = one;
        let k = keep[best.1];
        let mut i = 0;
        keep.retain(|b| {
            i += 1;
            i - 1 == best.1 || !corners(b).iter().all(|c| inside(&k, *c))
        });
    }
    keep.into_iter().map(|(at, turn, half)| Hard::Box { at, turn, half }).collect()
}

/// Convex pieces that follow the finished mesh.
fn hulls(m: &Made) -> Vec<Hard> {
    let mut at: Vec<V> = vec![];
    let mut tris: Vec<[u32; 3]> = vec![];
    for p in &m.parts {
        let n = at.len() as u32;
        at.extend(p.d.positions.iter().map(|p| p.map(f64::from)));
        tris.extend(p.d.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| i + n)));
    }
    kiln_phys::hull::pieces(&at, &tris, BOXES).into_iter().map(|(p, t)| Hard::Hull(p, t)).collect()
}

impl Hard {
    /// As numbers in the axes of the file: y is up.
    fn json(&self) -> Value {
        let to = |p: &V| conv::pos_b2g(p.map(|x| x as f32)).map(|x| (f64::from(x) * 1e4).round() / 1e4);
        match self {
            Hard::Box { at, turn, half } => {
                let q = conv::quat_b2g(*turn).map(|x| (x * 1e6).round() / 1e6);
                let s = conv::scale_swap(half.map(|x| x as f32 * 2.0)).map(|x| (f64::from(x) * 1e4).round() / 1e4);
                json!({"box": {"at": to(at), "size": s, "turn": q}})
            }
            Hard::Hull(p, _) => json!({"hull": p.iter().map(to).collect::<Vec<_>>()}),
        }
    }

    fn mesh(&self) -> PrimData {
        let (at, tris) = match self {
            Hard::Box { at, turn, half } => {
                let q: [[u32; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
                let t = q.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
                (corners(&(*at, *turn, *half)).to_vec(), t)
            }
            Hard::Hull(p, t) => (p.clone(), t.clone()),
        };
        PrimData {
            positions: at.iter().map(|p| p.map(|x| x as f32)).collect(),
            indices: tris.into_iter().flatten().collect(),
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------- the file

/// Where a node stands in the one above.
fn local(st: &Still, nodes: &[Node], i: usize) -> Transform {
    let (n, up) = (&nodes[i], &nodes[nodes[i].up]);
    if i == 0 {
        return Transform::default();
    }
    if let Some(o) = n.of.and_then(|i| st.object(i)) {
        let mut xf = o.xf;
        if n.up == 0 {
            xf.pos = std::array::from_fn(|k| xf.pos[k] - up.at[k][3] as f32);
        }
        return xf;
    }
    placed(&within(st, nodes, i))
}

/// The same for a node that no key moves.
fn within(st: &Still, nodes: &[Node], i: usize) -> Mat4 {
    let (n, up) = (&nodes[i], &nodes[nodes[i].up]);
    match n.id.zip(up.of).and_then(|(id, of)| st.between(id, of)) {
        Some(m) if n.copy.is_some() => m,
        Some(m) => stiff(&m),
        None => math::mat4_affine_inverse(&up.at).map_or(n.at, |b| math::mat4_mul(&b, &n.at)),
    }
}

fn placed(m: &Mat4) -> Transform {
    let (t, q, s) = math::mat4_decompose(m);
    Transform {
        pos: t.map(|x| x as f32),
        rot: math::quat_to_euler(math::quat_normalize(q)).map(|x| x as f32),
        scale: s.map(|x| if (x - 1.0).abs() < 1e-6 { 1.0 } else { x as f32 }),
    }
}

/// The materials of the file as they are used.
fn material(o: &mut Scene, had: &mut BTreeMap<usize, Id>, mats: &Mats, i: usize) -> Id {
    if let Some(id) = had.get(&i) {
        return *id;
    }
    let mut m = mats.list[i].clone();
    m.id = o.alloc_id();
    let (first, mut k) = (m.name.clone(), 2);
    while o.materials.iter().any(|x| x.name == m.name) {
        m.name = format!("{first}_{k}");
        k += 1;
    }
    had.insert(i, m.id);
    o.materials.push(m);
    o.materials[o.materials.len() - 1].id
}

fn mesh(o: &mut Scene, name: String, prims: Vec<PrimData>, mats: Vec<Id>) -> Id {
    let id = o.alloc_id();
    o.meshes.push(Mesh { id, name, src: MeshSrc::Inline(Box::new(MeshData { prims })), mats, targets: vec![], extras: Extras::new() });
    id
}

fn inst(mesh: Id, skin: Option<Id>, morph: Vec<f32>) -> ObjKind {
    ObjKind::Mesh(MeshInst { mesh, skin, morph, outline: None })
}

fn put(o: &mut Scene, name: String, parent: Option<Id>, xf: Transform, kind: ObjKind) -> usize {
    o.add_object(Object { parent, xf, kind, ..Object::new(Id(0), &name) });
    o.objects.len() - 1
}

/// The file, a line on what moves in it, and one on what weighs most.
#[allow(clippy::too_many_arguments)]
fn write(st: &Still, name: &str, how: &How, nodes: &[Node], made: &mut [Made], bent: &[Bent], clips: Vec<(String, Vec<Track>)>, mats: &Mats, assets: &mut Assets, left: &mut Left) -> Result<(Vec<u8>, Option<String>, String), Error> {
    let mut o = Scene::new(name);
    (o.timeline.fps, o.timeline.start, o.timeline.end) = (st.s.timeline.fps, st.s.timeline.start, st.s.timeline.end);
    let mut had = BTreeMap::new();
    let mut meshes: Vec<(Id, Vec<(Id, f64)>)> = vec![];
    for m in made.iter_mut() {
        let ids: Vec<Id> = m.parts.iter().map(|p| material(&mut o, &mut had, mats, p.mat)).collect();
        let near = mesh(&mut o, m.name.clone(), m.parts.iter_mut().map(|p| std::mem::take(&mut p.d)).collect(), ids.clone());
        let mut far = vec![];
        for (i, Far { d, from, mat }) in m.far.iter_mut().enumerate() {
            let ids = mat.map_or_else(|| ids.clone(), |k| vec![material(&mut o, &mut had, mats, k)]);
            let on = |k: &usize| !d.prims[*k].indices.is_empty();
            let keep: Vec<usize> = (0..d.prims.len()).filter(on).collect();
            let prims = keep.iter().map(|k| std::mem::take(&mut d.prims[*k])).collect();
            let id = mesh(&mut o, format!("{}_LOD{}", m.name, i + 1), prims, keep.iter().map(|k| ids[*k]).collect());
            far.push((id, *from));
        }
        meshes.push((near, far));
    }
    let root = nodes[0].at;
    for (i, n) in nodes.iter().enumerate() {
        let kind = n.made.map_or(ObjKind::Empty, |m| inst(meshes[m].0, None, vec![]));
        put(&mut o, n.name.clone(), None, local(st, nodes, i), kind);
    }
    let ids: Vec<Id> = o.objects.iter().map(|x| x.id).collect();
    for i in 1..nodes.len() {
        o.objects[i].parent = Some(ids[nodes[i].up]);
    }
    // meshes for far away stand beside the tree
    let mut far: Vec<(usize, Vec<usize>)> = vec![];
    for (i, n) in nodes.iter().enumerate() {
        let Some(m) = n.made else { continue };
        if !meshes[m].1.is_empty() {
            let (xf, up) = (o.objects[i].xf, o.objects[i].parent);
            let list = meshes[m].1.clone();
            let from: Vec<f64> = list.iter().map(|l| (l.1 * 10.0).round() / 10.0).collect();
            o.objects[i].extras.insert("lod_metres".into(), json!(from));
            let on = list.iter().enumerate().map(|(k, l)| put(&mut o, format!("{}_LOD{}", n.name, k + 1), up, xf, inst(l.0, None, vec![])));
            let on = on.collect();
            far.push((i, on));
        }
        if made[m].solids.is_empty() {
            continue;
        }
        if matches!(how.engine, Engine::Any | Engine::Three) {
            let all: Vec<Value> = made[m].solids.iter().map(Hard::json).collect();
            o.objects[i].extras.insert("colliders".into(), json!(all));
            if !n.places.is_empty() {
                o.objects[i].extras.insert("places".into(), n.places.iter().map(|m| spot(&placed(m))).collect());
            }
            continue;
        }
        for (k, h) in made[m].solids.iter().enumerate() {
            let name = match (how.engine, h) {
                (Engine::Godot, _) => format!("{}_{k:02}-convcolonly", n.name),
                (_, Hard::Box { .. }) => format!("UBX_{}_{k:02}", n.name),
                _ => format!("UCX_{}_{k:02}", n.name),
            };
            let id = mesh(&mut o, name.clone(), vec![h.mesh()], vec![]);
            put(&mut o, name, Some(ids[i]), Transform::default(), inst(id, None, vec![]));
        }
    }
    if how.lights {
        lamps(st, &root, &mut o, left);
    }
    let line = moving(st, nodes, &ids, made, bent, &meshes.iter().map(|m| m.0).collect::<Vec<_>>(), clips, &mut o);
    let (_, mut p) = export::written(&o, assets, false)?;
    beside(&mut p, &far);
    let web = how.engine == Engine::Three;
    halve(&mut p, how.small || web);
    if web {
        let (kin, many) = kin(nodes, &far);
        three::pack(&mut p, &kin, &many);
    }
    let weighs = weighs(&p, how);
    Ok((p.glb()?, line, weighs))
}

/// A place as numbers in the axes of the file.
fn spot(xf: &Transform) -> Value {
    let (t, q, s) = conv::ir_to_trs(xf, false, false);
    let to = |v: &[f32], by: f64| v.iter().map(|x| (f64::from(*x) * by).round() / by).collect::<Vec<_>>();
    json!({"at": to(&t, 1e4), "turn": to(&q, 1e6), "scale": to(&s, 1e6)})
}

/// Which nodes show the same mesh or one that stands in for it far away, and which of them show it at many places.
fn kin(nodes: &[Node], far: &[(usize, Vec<usize>)]) -> (Vec<three::Kin>, Vec<three::Many>) {
    let mut by: BTreeMap<usize, three::Kin> = BTreeMap::new();
    let mut many = vec![];
    for (i, x) in nodes.iter().enumerate() {
        let Some(m) = x.made else { continue };
        let beside = far.iter().filter(|f| f.0 == i).flat_map(|f| f.1.iter().copied());
        let own: Vec<usize> = std::iter::once(i).chain(beside).collect();
        if !x.places.is_empty() {
            many.push(three::Many { nodes: own.clone(), at: x.places.iter().map(placed).collect() });
        }
        // the squares of one place touch all along their edges: only the same numbers in the same axes leave no gap there
        if x.cut {
            continue;
        }
        let k = by.entry(m).or_insert(three::Kin { nodes: vec![], scale: 0.0 });
        k.nodes.extend(own);
        k.scale = k.scale.max(largest(x));
    }
    (by.into_values().collect(), many)
}

/// The largest size a node shows its mesh in.
fn largest(x: &Node) -> f64 {
    scale(&x.at) * x.places.iter().map(scale).reduce(f64::max).unwrap_or(1.0)
}

/// Lamps at their places.
fn lamps(st: &Still, root: &Mat4, o: &mut Scene, left: &mut Left) {
    let at = st.s.world_matrices();
    let back = math::mat4_affine_inverse(root).unwrap_or(math::IDENTITY);
    for l in st.s.objects.iter().filter(|l| l.visible) {
        let ObjKind::Light(k) = &l.kind else { continue };
        if k.kind == LightKind::Area {
            left.add("area lights (glTF has none)");
            continue;
        }
        let m = at.get(&l.id).map_or(math::IDENTITY, |m| math::mat4_mul(&back, m));
        put(o, l.name.clone(), None, placed(&stiff(&m)), l.kind.clone());
    }
}

/// Bodies with their joints, and the clips with no more keys than show.
#[allow(clippy::too_many_arguments)]
fn moving(st: &Still, nodes: &[Node], ids: &[Id], made: &[Made], bent: &[Bent], meshes: &[Id], clips: Vec<(String, Vec<Track>)>, o: &mut Scene) -> Option<String> {
    let new: HashMap<Id, usize> = nodes.iter().enumerate().filter_map(|(i, n)| Some((n.of?, i))).collect();
    let mut skins: HashMap<Id, Id> = HashMap::new();
    for (b, mesh) in bent.iter().zip(&meshes[made.len() - bent.len()..]) {
        if let Some(m) = o.meshes.iter_mut().find(|m| m.id == *mesh) {
            m.targets.clone_from(&b.names);
        }
        for x in b.of.iter().filter_map(|i| st.object(*i)) {
            let (Some(i), ObjKind::Mesh(mi)) = (new.get(&x.id), &x.kind) else { continue };
            let skin = mi.skin.and_then(|k| st.s.skins.iter().find(|x| x.id == k)).and_then(|k| {
                if let Some(id) = skins.get(&k.id) {
                    return Some(*id);
                }
                let to = |j: &Id| new.get(j).map(|i| ids[*i]);
                let joints: Option<Vec<Id>> = k.joints.iter().map(to).collect();
                let id = o.alloc_id();
                o.skins.push(Skin { id, name: k.name.clone(), joints: joints?, root: k.root.as_ref().and_then(to), ibm: k.ibm.clone() });
                skins.insert(k.id, id);
                Some(id)
            });
            let kind = inst(*mesh, skin, mi.morph.clone());
            if o.objects[*i].kind == ObjKind::Empty {
                o.objects[*i].kind = kind;
            } else {
                // still things hang on it too
                put(o, format!("{}_body", x.name), Some(ids[*i]), Transform::default(), kind);
            }
        }
    }
    // by node, and how far each may stray
    let far = reaches(st, nodes, made, bent, &new);
    let shape: HashMap<Id, f64> = bent.iter().flat_map(|b| b.of.iter().map(|i| (*i, widest(b)))).collect();
    let keys = |c: &[(String, Vec<(usize, Track)>)]| c.iter().flat_map(|c| &c.1).map(|t| t.1.times.len()).sum::<usize>();
    let mut all: Vec<(String, Vec<(usize, Track)>)> = vec![];
    for (name, tracks) in clips {
        let fits = |t: &Track| export::gltf_prop(t.prop) && !t.times.is_empty() && (t.prop != Prop::Morph || shape.contains_key(&t.target));
        let mut on: Vec<(usize, Track)> = tracks.into_iter().filter(fits).filter_map(|t| Some((*new.get(&t.target)?, t))).collect();
        for (i, t) in on.iter_mut().filter(|x| x.1.prop == Prop::Pos && nodes[x.0].up == 0) {
            let (w, from) = if t.interp == Interp::Cubic { (9, 3) } else { (3, 0) };
            for v in t.values.chunks_mut(w) {
                (0..3).for_each(|k| v[from + k] -= nodes[nodes[*i].up].at[k][3] as f32);
            }
        }
        if !on.is_empty() {
            all.push((name, on));
        }
    }
    if all.is_empty() {
        return None;
    }
    let (had, many) = (keys(&all), all.iter().map(|c| c.1.len()).sum::<usize>());
    let slack = |i: usize, t: &Track| -> f64 {
        let pixel = STRAY / SHARP * near(2.0 * far[i], st.whole);
        let turn = pixel / far[i];
        match t.prop {
            Prop::Pos => pixel / scale(&nodes[nodes[i].up].at).max(1e-9),
            Prop::Morph => STRAY / SHARP * nearest(st.whole) / shape.get(&t.target).copied().unwrap_or(1.0).max(1e-9),
            Prop::Scale => turn * o.objects[i].xf.scale.iter().fold(1e-6f64, |a, s| a.max(f64::from(s.abs()))),
            _ => turn,
        }
    };
    let ends: Vec<f32> = all.par_iter_mut()
        .map(|(_, tracks)| {
            let end = tracks.iter().filter_map(|t| t.1.times.last()).fold(f32::MIN, |a, b| a.max(*b));
            tracks.iter_mut().for_each(|(i, t)| thin(t, slack(*i, t)));
            end
        })
        .collect();
    // what stands where it stands anyway, in every clip, needs no track
    let mut stay: HashMap<(usize, Prop), bool> = HashMap::new();
    for (i, t) in all.iter().flat_map(|c| &c.1) {
        let xf = &o.objects[*i].xf;
        let rest: Vec<f32> = match t.prop {
            Prop::Pos => xf.pos.to_vec(),
            Prop::Scale => xf.scale.to_vec(),
            Prop::Rot => xf.rot.to_vec(),
            Prop::Quat => math::euler_to_quat(xf.rot.map(f64::from)).map(|x| x as f32).to_vec(),
            _ => vec![],
        };
        let on = t.times.len() == 1 && rest.len() == t.values.len() && f64::from(apart(t.prop, &rest, &t.values)) <= slack(*i, t);
        *stay.entry((*i, t.prop.group())).or_insert(true) &= on;
    }
    for ((name, mut tracks), end) in all.into_iter().zip(ends) {
        let first = tracks.first().cloned();
        tracks.retain(|(i, t)| !stay[&(*i, t.prop.group())]);
        tracks.extend(first.filter(|_| tracks.is_empty()));
        // it lasts as long as it did
        if tracks.iter().all(|t| t.1.times.last().is_none_or(|l| *l < end)) {
            if let Some((_, t)) = tracks.iter_mut().find(|t| t.1.times.len() == 1) {
                t.times.push(end);
                t.values.extend_from_within(..);
            }
        }
        let tracks: Vec<Track> = tracks.into_iter().map(|(i, t)| Track { target: ids[i], ..t }).collect();
        let id = o.alloc_id();
        o.clips.push(Clip { id, name, src: None, bind: vec![], tracks, extras: Extras::new() });
    }
    let (now, few) = (o.clips.iter().flat_map(|c| &c.tracks).map(|t| t.times.len()).sum(), o.clips.iter().map(|c| c.tracks.len()).sum());
    let s = if o.clips.len() == 1 { "" } else { "s" };
    Some(format!("movement: {} clip{s}, {} tracks (from {}), {} keys (from {})", o.clips.len(), n(few), n(many), n(now), n(had)))
}

/// How far from its node the farthest point is that it moves, metres, for every node.
fn reaches(st: &Still, nodes: &[Node], made: &[Made], bent: &[Bent], new: &HashMap<Id, usize>) -> Vec<f64> {
    let long = |v: V| dot(v, v).sqrt();
    let mut own = vec![0.05f64; nodes.len()];
    for (o, n) in own.iter_mut().zip(nodes) {
        if let Some(m) = n.made.map(|m| &made[m]).filter(|m| m.lo[0] <= m.hi[0]) {
            let r = long(std::array::from_fn(|k| m.lo[k].abs().max(m.hi[k].abs())));
            let there = |p: &Mat4| long(std::array::from_fn(|k| p[k][3])) + r * scale(p);
            *o = o.max(n.places.iter().map(there).reduce(f64::max).unwrap_or(r) * scale(&n.at));
        }
    }
    for (b, x) in bent.iter().flat_map(|b| b.of.iter().filter_map(|i| st.object(*i)).map(move |x| (b, x))) {
        let ObjKind::Mesh(mi) = &x.kind else { continue };
        let skin = mi.skin.and_then(|k| st.s.skins.iter().find(|x| x.id == k));
        let joints: Vec<Option<usize>> = skin.map_or(vec![], |k| k.joints.iter().map(|j| new.get(j).copied()).collect());
        for p in &b.d.prims {
            for (i, at) in p.positions.iter().enumerate() {
                let at = at.map(f64::from);
                if joints.is_empty() {
                    if let Some(k) = new.get(&x.id) {
                        own[*k] = own[*k].max(long(at) * scale(&b.at));
                    }
                    continue;
                }
                let held = p.joints.get(i).into_iter().flatten().zip(p.weights.get(i).into_iter().flatten());
                for (j, _) in held.filter(|h| *h.1 > 0.05) {
                    if let (Some(Some(k)), Some(m)) = (joints.get(*j as usize), b.ibm.get(*j as usize)) {
                        own[*k] = own[*k].max(long(math::mat4_point(m, at)) * scale(&nodes[*k].at));
                    }
                }
            }
        }
    }
    let mut out = own.clone();
    for (i, &far) in own.iter().enumerate() {
        let (mut k, mut l) = (i, far);
        for _ in 0..nodes.len() {
            if k == 0 {
                break;
            }
            let up = nodes[k].up;
            l += long(std::array::from_fn(|c| nodes[k].at[c][3] - nodes[up].at[c][3]));
            k = up;
            out[k] = out[k].max(l);
        }
    }
    out
}

/// The way of the point that a shape of a body moves farthest, metres.
fn widest(b: &Bent) -> f64 {
    let all = b.d.prims.iter().flat_map(|p| &p.targets).flat_map(|t| &t.positions);
    all.map(|d| dot(d.map(f64::from), d.map(f64::from))).fold(0.0, f64::max).sqrt() * scale(&b.at)
}

/// How far two values are apart: the angle of a turn, or the most of any number.
fn apart(p: Prop, a: &[f32], b: &[f32]) -> f32 {
    let by = |s: f32| a.iter().zip(b).map(|(a, b)| (a - b * s).powi(2)).sum::<f32>().sqrt();
    if p == Prop::Quat { 2.0 * by(1.0).min(by(-1.0)) } else { a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max) }
}

/// Drops the keys that say what those beside them say, to `slack` in the units of [`apart`].
fn thin(t: &mut Track, slack: f64) {
    let (n, w) = (t.times.len(), t.width());
    if t.interp == Interp::Cubic || n < 2 || w == 0 {
        return;
    }
    let v = |k: usize| &t.values[k * w..(k + 1) * w];
    let turn = |k: usize| math::quat_normalize(std::array::from_fn(|c| f64::from(v(k)[c])));
    let quat = t.prop == Prop::Quat && w == 4;
    // how far key `i` is from the way from `a` to `b`
    let off = |a: usize, b: usize, i: usize| -> f64 {
        let u = if a == b { 0.0 } else { (t.times[i] - t.times[a]) / (t.times[b] - t.times[a]).max(1e-9) };
        let way: Vec<f32> = if quat {
            crate::moves::slerp(turn(a), turn(b), f64::from(u)).map(|x| x as f32).to_vec()
        } else {
            v(a).iter().zip(v(b)).map(|(x, y)| x + (y - x) * u).collect()
        };
        let is: Vec<f32> = if quat { turn(i).map(|x| x as f32).to_vec() } else { v(i).to_vec() };
        f64::from(apart(t.prop, &way, &is))
    };
    let mut keep = vec![false; n];
    keep[0] = true;
    if (1..n).any(|i| off(0, 0, i) > slack) {
        if t.interp != Interp::Linear {
            return;
        }
        keep[n - 1] = true;
        let mut todo = vec![(0, n - 1)];
        while let Some((a, b)) = todo.pop() {
            let worst = (a + 1..b).map(|i| (off(a, b, i), i)).max_by(|x, y| x.0.total_cmp(&y.0));
            if let Some((_, i)) = worst.filter(|x| x.0 > slack) {
                keep[i] = true;
                todo.extend([(a, i), (i, b)]);
            }
        }
        // times of its own cost more than a few keys of a track that shares them
        let left = keep.iter().filter(|k| **k).count();
        if left * (w + 1) * 4 + 160 > n * w * 4 {
            return;
        }
    }
    t.values = (0..n).filter(|k| keep[*k]).flat_map(|k| v(k).to_vec()).collect();
    let mut k = keep.iter();
    t.times.retain(|_| k.next() == Some(&true));
}

/// Takes the nodes for far away out of the tree and names them at their first one (`MSFT_lod`).
fn beside(p: &mut Parts, far: &[(usize, Vec<usize>)]) {
    if far.is_empty() {
        return;
    }
    let out: HashSet<u64> = far.iter().flat_map(|f| &f.1).map(|i| *i as u64).collect();
    let thin = |v: &mut Value| {
        if let Some(l) = v.as_array_mut() {
            l.retain(|i| i.as_u64().is_none_or(|i| !out.contains(&i)));
        }
    };
    thin(&mut p.root["scenes"][0]["nodes"]);
    if let Some(nodes) = p.root["nodes"].as_array_mut() {
        for n in nodes.iter_mut() {
            if let Some(c) = n.get_mut("children") {
                thin(c);
            }
            if n.get("children").and_then(Value::as_array).is_some_and(Vec::is_empty) {
                n.as_object_mut().map(|n| n.remove("children"));
            }
        }
        for (i, l) in far {
            nodes[*i]["extensions"]["MSFT_lod"] = json!({"ids": l});
        }
    }
    let used = &mut p.root["extensionsUsed"];
    if !used.is_array() {
        *used = json!([]);
    }
    if let Some(l) = used.as_array_mut().filter(|l| l.iter().all(|x| x != "MSFT_lod")) {
        l.push(json!("MSFT_lod"));
    }
}

/// Two bytes for numbers that need no more: colours, as in most files, and with `small` UVs, weights and turns.
fn halve(p: &mut Parts, small: bool) {
    #[derive(Clone, Copy, PartialEq)]
    enum Is {
        Share,
        Weight,
        Turn,
    }
    let mut todo: BTreeMap<usize, Is> = BTreeMap::new();
    // the bones that go with weights
    let mut bones: HashMap<usize, HashSet<usize>> = HashMap::new();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    for a in p.root["meshes"].as_array().into_iter().flatten().filter_map(|m| m["primitives"].as_array()).flatten() {
        for (k, v) in a["attributes"].as_object().into_iter().flatten() {
            if let Some((w, j)) = k.strip_prefix("WEIGHTS").and_then(|n| Some((v.as_u64()?, a["attributes"][&format!("JOINTS{n}")].as_u64()?))) {
                bones.entry(w as usize).or_default().insert(j as usize);
            }
            let is = match k.split('_').next() {
                Some("COLOR") => Is::Share,
                Some("TEXCOORD") if small => Is::Share,
                Some("WEIGHTS") if small => Is::Weight,
                _ => continue,
            };
            todo.extend(v.as_u64().map(|i| (i as usize, is)));
        }
    }
    for a in p.root["animations"].as_array().into_iter().flatten().filter(|_| small) {
        let samplers = list(&a["samplers"]);
        for c in list(&a["channels"]).iter().filter(|c| c["target"]["path"] == "rotation") {
            let s = c["sampler"].as_u64().and_then(|s| samplers.get(s as usize)).filter(|s| s["interpolation"] != "CUBICSPLINE");
            todo.extend(s.and_then(|s| s["output"].as_u64()).map(|i| (i as usize, Is::Turn)));
        }
    }
    let two = |x: f32| (x * 65535.0).round() as u16;
    let whole = |w: &[f32; 4]| {
        // what rounding leaves over goes to the largest: together they are exactly one
        let sum: f32 = w.iter().sum();
        let mut out = w.map(|x| two(x / sum));
        let most = (0..4).fold(0, |a, b| if w[b] > w[a] { b } else { a });
        out[most] = 65535 - (0..4).filter(|k| *k != most).map(|k| out[k]).sum::<u16>();
        out
    };
    let place = |root: &Value, i: usize| {
        let v = root["accessors"][i]["bufferView"].as_u64()? as usize;
        Some((v, root["bufferViews"][v]["buffer"].as_u64()? as usize))
    };
    for (i, is) in todo {
        let Some((v, b)) = place(&p.root, i) else { continue };
        let f: Vec<f32> = p.bufs[b].as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
        let new: Vec<u8> = match is {
            Is::Turn => f.iter().flat_map(|x| ((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect(),
            Is::Weight if f.as_chunks::<4>().0.iter().all(|w| w.iter().all(|x| *x >= 0.0) && w.iter().sum::<f32>() > 0.0) => {
                f.as_chunks::<4>().0.iter().flat_map(whole).flat_map(u16::to_le_bytes).collect()
            }
            Is::Share if f.iter().all(|x| (0.0..=1.0).contains(x)) => f.iter().flat_map(|x| two(*x).to_le_bytes()).collect(),
            _ => continue,
        };
        p.root["accessors"][i]["componentType"] = json!(if is == Is::Turn { 5122 } else { 5123 });
        p.root["accessors"][i]["normalized"] = json!(true);
        p.root["bufferViews"][v]["byteLength"] = json!(new.len());
        // a weight that is nothing now: its bone has to be the first one
        for j in bones.get(&i).into_iter().flatten().filter(|_| is == Is::Weight) {
            let Some((_, j)) = place(&p.root, *j) else { continue };
            let wide = (p.bufs[j].len() / (new.len() / 2)).max(1);
            for (to, w) in p.bufs[j].chunks_exact_mut(wide).zip(new.as_chunks::<2>().0) {
                if *w == [0, 0] {
                    to.fill(0);
                }
            }
        }
        p.bufs[b] = new;
    }
}

// ---------------------------------------------------------------- what it says

fn n(x: usize) -> String {
    let s = x.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            o.push(',');
        }
        o.push(c);
    }
    o
}

/// What weighs most in a file: its pictures and meshes, the heaviest by name, and the room they take on the graphics card. And
/// the words that make it lighter.
fn weighs(p: &Parts, how: &How) -> String {
    let len = |v: &Value| Some(p.bufs[p.root["bufferViews"][v.as_u64()? as usize]["buffer"].as_u64()? as usize].len());
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let kb = |b: usize| n(b.div_ceil(1024));
    let mut card = 0;
    let mut pics: Vec<(String, usize)> = vec![];
    for i in list(&p.root["images"]) {
        let Some(l) = len(&i["bufferView"]) else { continue };
        let v = i["bufferView"].as_u64().unwrap_or(0) as usize;
        let b = &p.bufs[p.root["bufferViews"][v]["buffer"].as_u64().unwrap_or(0) as usize];
        let is = |b: &[u8]| image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok();
        let [w, h] = crate::webp::size(b).or_else(|| is(b).map(|(w, h)| [w, h])).unwrap_or_default();
        // four bytes a texel, and a third more for its smaller copies
        card += w as usize * h as usize * 16 / 3;
        pics.push((i["name"].as_str().unwrap_or("picture").into(), l));
    }
    let mut had: HashSet<u64> = HashSet::new();
    let mut meshes: Vec<(String, usize)> = vec![];
    for m in list(&p.root["meshes"]) {
        let mut l = 0;
        for a in list(&m["primitives"]) {
            let all = std::iter::once(&a["attributes"]).chain(a["targets"].as_array().into_iter().flatten());
            let of = all.filter_map(|v| v.as_object()).flat_map(|o| o.values()).chain(a.get("indices"));
            for i in of.filter_map(Value::as_u64).filter(|i| had.insert(*i)) {
                l += len(&p.root["accessors"][i as usize]["bufferView"]).unwrap_or(0);
            }
        }
        meshes.push((m["name"].as_str().unwrap_or("mesh").into(), l));
    }
    let part = |what: &str, l: &mut Vec<(String, usize)>| {
        let all: usize = l.iter().map(|x| x.1).sum();
        l.sort_by_key(|x| std::cmp::Reverse(x.1));
        let first: Vec<String> = l.iter().take(3).map(|x| format!("{} {}", x.0, kb(x.1))).collect();
        (all, format!("{what} {} KB ({}{})", kb(all), first.join(", "), if l.len() > 3 { ", .." } else { "" }))
    };
    let (a, pics) = part("pictures", &mut pics);
    let (b, meshes) = part("meshes", &mut meshes);
    card += b;
    let mut words = vec![];
    if a > b {
        words.push(format!("tex={}", (how.tex / 2).max(16)));
    } else {
        words.push(if how.tris > 0 { format!("tris={}", how.tris / 2) } else { "tris=N".into() });
        words.extend((!how.small && how.engine != Engine::Three).then(|| "small".to_string()));
    }
    words.extend((how.engine == Engine::Any).then(|| "for=three (web pages)".to_string()));
    let both = if a == 0 { meshes } else if b > a { format!("{meshes}, {pics}") } else { format!("{pics}, {meshes}") };
    format!("weight: {both}; {} MB on the graphics card. Lighter: {}", n(card.div_ceil(1 << 20)), words.join(", "))
}

/// Draw calls of a whole file, when a mesh takes so many: one node that stands at many places counts once.
fn calls(nodes: &[Node], made: &[Made], bent: &[Bent], of: impl Fn(&Made) -> usize) -> usize {
    let still = made.len() - bent.len();
    let often = |i: usize| if i < still { nodes.iter().filter(|x| x.made == Some(i)).count() } else { bent[i - still].of.len() };
    made.iter().enumerate().map(|(i, m)| often(i) * of(m)).sum()
}

fn report(nodes: &[Node], made: &[Made], bent: &[Bent], mats: &Mats) -> Vec<String> {
    const LINES: usize = 8;
    let still = made.len() - bent.len();
    let seen = |m: usize| nodes.iter().filter(|x| x.made == Some(m)).map(|x| x.places.len().max(1)).sum();
    let uses = |m: usize| if m < still { seen(m) } else { bent[m - still].of.len() };
    let tris = |m: &Made| m.parts.iter().map(|p| p.d.indices.len() / 3).sum::<usize>();
    let sum = |f: &dyn Fn(&Made) -> usize| made.iter().enumerate().map(|(i, m)| uses(i) * f(m)).sum::<usize>();
    let (now, had, draws) = (sum(&tris), sum(&|m| m.had), calls(nodes, made, bent, |m| m.parts.len()));
    let s = |x: usize| if x == 1 { "" } else { "s" };
    let mut out = vec![format!(
        "{} node{}, {} draw call{}, {} triangles (from {})",
        n(nodes.len()), s(nodes.len()), n(draws), s(draws), n(now), n(had)
    )];
    let mut by: Vec<usize> = (0..made.len()).collect();
    by.sort_by_key(|i| std::cmp::Reverse(uses(*i) * tris(&made[*i])));
    for i in by.iter().take(LINES) {
        let m = &made[*i];
        let mut parts: Vec<&Part> = m.parts.iter().collect();
        parts.sort_by_key(|p| std::cmp::Reverse(p.d.indices.len()));
        let list = parts.iter().take(6).map(|p| format!("{} {}", mats.list[p.mat].name, n(p.d.indices.len() / 3)));
        let body = i.checked_sub(still).map(|i| &bent[i]);
        let has = body.map_or([0; 2], |b| [b.ibm.len(), b.d.prims.first().map_or(0, |p| p.targets.len())]);
        let has = ["bone", "shape"].iter().zip(has).filter(|x| x.1 > 0).map(|(w, k)| format!("; {} {w}{}", n(k), s(k)));
        let many = if uses(*i) > 1 { format!(" x{}", uses(*i)) } else { String::new() };
        let more = if parts.len() > 6 { format!(" +{} more", parts.len() - 6) } else { String::new() };
        let size: Vec<String> = (0..3).map(|k| format!("{:.2}", m.hi[k] - m.lo[k])).collect();
        out.push(format!("  {}{many}: {} m; {}{more}{}", m.name, size.join(" x "), list.collect::<Vec<_>>().join(", "), has.collect::<String>()));
        if !m.far.is_empty() {
            let what = |f: &Far| if f.mat.is_some() { format!("flat pictures ({} triangles)", lod::count(&f.d)) } else { n(lod::count(&f.d)) };
            let l = m.far.iter().map(|f| format!("{} from {:.0} m", what(f), f.from.max(1.0)));
            out.push(format!("    far away: {}", l.collect::<Vec<_>>().join(", ")));
        }
        if !m.solids.is_empty() {
            let boxes = m.solids.iter().filter(|h| matches!(h, Hard::Box { .. })).count();
            let what = if boxes > 0 { "box" } else { "hull" };
            let k = m.solids.len();
            out.push(format!("    to bump into: {k} {what}{}", if k == 1 { "" } else if boxes > 0 { "es" } else { "s" }));
        }
    }
    if made.len() > LINES {
        out.push(format!("  and {} more", made.len() - LINES));
    }
    out
}
