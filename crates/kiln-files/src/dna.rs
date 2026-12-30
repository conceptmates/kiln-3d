//! MetaHuman faces and bodies (`.dna`): meshes, bones and shape keys at rest, and how the controls of the rig move them.
//!
//! The layout and the sums are those of Epic's [OpenRigLogic](https://github.com/EpicGames/OpenRigLogic) (MIT), written anew.
//! Files from version 2.1 on are read. Layers with neural networks and helpers for bodies are left out ([`Dna::skipped`]).
//!
//! ```
//! use kiln_files::dna::Dna;
//! let mut d = Dna { raw: vec!["jawOpen".into()], joints: vec!["jaw".into()], ..Default::default() };
//! // the joint turns by 30 degrees about x (row 3 of its nine) when the control is at 1
//! d.groups.push(kiln_files::dna::Group { rows: vec![1], from: vec![0], to: vec![3], values: vec![30.0], joints: vec![0] });
//! assert_eq!(d.face(&[0.5]).joints[0][3], 15.0);
//! ```
use crate::face::{inverse, Part};
use crate::mesh::{cross, dot, triangles, unit};
use crate::model::*;
use crate::retarget::qmul;
use crate::{err, Error, Opts};
use std::collections::HashMap;

/// Which of a kind of things each level of detail has: level `l` those in `lists[rows[l]]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lods {
    pub rows: Vec<u16>,
    pub lists: Vec<Vec<u16>>,
}

/// Pieces of straight lines: output `to` gets `slope * x + cut` while `x`, input `from`, lies between `low` and `high`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lines {
    pub from: Vec<u16>,
    pub to: Vec<u16>,
    pub low: Vec<f32>,
    pub high: Vec<f32>,
    pub slope: Vec<f32>,
    pub cut: Vec<f32>,
}

/// A block of the matrix that turns controls into joints: `values`, row by row, one column for each control in `from`.
/// Row `to` is nine times the joint, and then place x, y, z, turn x, y, z, size x, y, z.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    /// How many rows each level of detail takes.
    pub rows: Vec<u16>,
    pub from: Vec<u16>,
    pub to: Vec<u16>,
    pub values: Vec<f32>,
    pub joints: Vec<u16>,
}

/// Offsets of a shape key for some points of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub moves: Vec<V3>,
    pub points: Vec<u32>,
    pub channel: u16,
}

/// A mesh as it lies in the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shell {
    pub pos: Vec<V3>,
    pub uv: [Vec<f32>; 2],
    pub nor: Vec<V3>,
    /// Of each corner the point, the texture place and the normal.
    pub corners: [Vec<u32>; 3],
    pub faces: Vec<Vec<u32>>,
    /// The most bones a point hangs on.
    pub most: u16,
    pub skin: Vec<(Vec<f32>, Vec<u16>)>,
    pub targets: Vec<Target>,
}

/// A `.dna` file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dna {
    pub version: [u16; 2],
    pub name: String,
    /// Archetype, gender, age.
    pub kind: [u16; 3],
    pub meta: Vec<(String, String)>,
    /// Places in centimetres (0) or metres (1), turns in degrees (0) or radians (1).
    pub units: [u16; 2],
    /// Where x, y and z point, seen by the figure: left 0, right 1, up 2, down 3, front 4, back 5.
    pub axes: [u16; 3],
    /// The order of a joint's three turns (xyz 0, xzy 1, yxz 2, yzx 3, zxy 4, zyx 5), and the sign of each.
    pub turns: [u32; 4],
    /// Corners of a face run round against the clock (0) or with it (1), in the sense of the cross product and the normals.
    pub clock: u8,
    /// How many levels of detail, and the coarsest.
    pub levels: [u16; 2],
    pub words: [String; 2],
    /// Joints, shape keys, maps and meshes of each level of detail.
    pub lods: [Lods; 4],
    /// Controls of the panel an artist moves.
    pub gui: Vec<String>,
    /// Controls of the rig, 0 to 1 each.
    pub raw: Vec<String>,
    pub joints: Vec<String>,
    pub shapes: Vec<String>,
    /// Weights for wrinkle maps.
    pub maps: Vec<String>,
    pub meshes: Vec<String>,
    /// Pairs of mesh and shape key.
    pub mesh_shapes: [Vec<u16>; 2],
    /// Of each joint; a root is its own.
    pub parents: Vec<u16>,
    /// Places and turns of the joints at rest, from their parents.
    pub rest: [Vec<V3>; 2],
    /// How many corrections there are for several controls at once.
    pub psds: u16,
    pub from_gui: Lines,
    pub psd_rows: Vec<u16>,
    pub psd_cols: Vec<u16>,
    pub psd_values: Vec<f32>,
    /// Rows and columns of the matrix.
    pub size: [u16; 2],
    pub groups: Vec<Group>,
    /// How many of `shape_from` and `shape_to` each level of detail takes.
    pub shape_rows: Vec<u16>,
    pub shape_from: Vec<u16>,
    pub shape_to: Vec<u16>,
    pub map_rows: Vec<u16>,
    pub map_lines: Lines,
    pub shells: Vec<Shell>,
    /// Layers of the file that are not read.
    pub skipped: Vec<String>,
}

/// What the face does: how each joint leaves its rest (place, turn, size), and the weights of shape keys and maps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    pub joints: Vec<[f32; 9]>,
    pub shapes: Vec<f32>,
    pub maps: Vec<f32>,
}

pub(crate) fn read(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let d = Dna::read(b)?;
    match (o.bones, o.face.is_empty()) {
        (true, false) => err("face= bends the meshes, bones=true brings the rig to bend them with: one of the two"),
        (true, true) => d.model(o.scale),
        _ => d.meshes_only(o),
    }
}

/// Meshes with one of these in their name are films of water or of a shadow: over the eyes, along the lids, on the teeth.
const FILMS: [&str; 3] = ["eyeshell", "eyeedge", "saliva"];

/// From the space of a file to glTF's: there the left of the figure is +x, up +y, and it looks to +z, in metres.
pub(crate) struct Space {
    /// Where its x, y and z point.
    pub to: [V3; 3],
    /// Below 0 when it is a mirror image.
    pub hand: f32,
    size: f32,
    turns: [u32; 4],
    radians: bool,
}

impl Space {
    pub fn dir(&self, v: V3) -> V3 {
        std::array::from_fn(|k| (0..3).map(|i| self.to[i][k] * v[i]).sum())
    }

    pub fn place(&self, v: V3) -> V3 {
        self.dir(v).map(|x| x * self.size)
    }

    pub fn turn(&self, a: V3) -> Quat {
        let mut q = [0.0, 0.0, 0.0, 1.0];
        for i in ORDERS[self.turns[0] as usize] {
            let a = if self.radians { a[i].into() } else { f64::from(a[i]).to_radians() };
            let (s, c) = (a / 2.0).sin_cos();
            let mut one = [0.0, 0.0, 0.0, c];
            one[i] = if (self.turns[i + 1] as i32) < 0 { -s } else { s };
            q = qmul(one, q);
        }
        // seen in a mirror a turn goes the other way round
        let [x, y, z] = self.dir([q[0], q[1], q[2]].map(|x| x as f32 * self.hand));
        [x, y, z, q[3] as f32]
    }
}

type Res = Result<(), Error>;
/// More joints are refused; a MetaHuman has about 1,200 with its body.
const MOST_JOINTS: usize = 10_000;

/// One pass over the layout, out of a file or into one, so each field is named once. Numbers are big-endian.
struct Io<'a> {
    from: Option<&'a [u8]>,
    at: usize,
    out: Vec<u8>,
    /// Where it is, for errors.
    part: &'static str,
}

impl Io<'_> {
    fn raw<const N: usize>(&mut self, v: [u8; N]) -> Result<[u8; N], Error> {
        let Some(b) = self.from else {
            self.out.extend_from_slice(&v);
            return Ok(v);
        };
        let x = b.get(self.at..).and_then(|b| b.first_chunk::<N>()).copied();
        self.at += N;
        x.ok_or_else(|| Error(format!("cut off in its {}", self.part)))
    }
    fn u16(&mut self, v: &mut u16) -> Res {
        *v = u16::from_be_bytes(self.raw(v.to_be_bytes())?);
        Ok(())
    }
    fn u32(&mut self, v: &mut u32) -> Res {
        *v = u32::from_be_bytes(self.raw(v.to_be_bytes())?);
        Ok(())
    }
    fn f32(&mut self, v: &mut f32) -> Res {
        *v = f32::from_be_bytes(self.raw(v.to_be_bytes())?);
        if v.is_finite() {
            Ok(())
        } else {
            err(format!("a value in its {} is not a number", self.part))
        }
    }
    /// A list whose entries take `each` bytes or more.
    fn list<T: Clone + Default>(&mut self, v: &mut Vec<T>, each: usize, f: impl Fn(&mut Self, &mut T) -> Res) -> Res {
        let mut n = v.len() as u32;
        self.u32(&mut n)?;
        if let Some(b) = self.from {
            if n as usize > (b.len() - self.at) / each {
                return err(format!("cut off in its {}: a list of {n} does not fit", self.part));
            }
            *v = vec![T::default(); n as usize];
        }
        v.iter_mut().try_for_each(|x| f(self, x))
    }
    fn u16s(&mut self, v: &mut Vec<u16>) -> Res {
        self.list(v, 2, Self::u16)
    }
    fn u32s(&mut self, v: &mut Vec<u32>) -> Res {
        self.list(v, 4, Self::u32)
    }
    fn f32s(&mut self, v: &mut Vec<f32>) -> Res {
        self.list(v, 4, Self::f32)
    }
    fn text(&mut self, v: &mut String) -> Res {
        let mut b = std::mem::take(v).into_bytes();
        self.list(&mut b, 1, |s, x| s.raw([*x]).map(|b| *x = b[0]))?;
        *v = String::from_utf8_lossy(&b).into_owned();
        Ok(())
    }
    fn v3s(&mut self, v: &mut Vec<V3>) -> Res {
        let mut c: [Vec<f32>; 3] = std::array::from_fn(|i| v.iter().map(|p| p[i]).collect());
        c.iter_mut().try_for_each(|c| self.f32s(c))?;
        let [x, y, z] = &c;
        if x.len() != y.len() || x.len() != z.len() {
            return err(format!("its {} have {} x, {} y and {} z", self.part, x.len(), y.len(), z.len()));
        }
        *v = (0..x.len()).map(|i| [x[i], y[i], z[i]]).collect();
        Ok(())
    }
    fn lines(&mut self, v: &mut Lines) -> Res {
        self.u16s(&mut v.from)?;
        self.u16s(&mut v.to)?;
        [&mut v.low, &mut v.high, &mut v.slope, &mut v.cut].into_iter().try_for_each(|x| self.f32s(x))
    }

    fn here(&self) -> usize {
        if self.from.is_some() { self.at } else { self.out.len() }
    }
    fn put(&mut self, slot: usize, v: usize) {
        self.out[slot..slot + 4].copy_from_slice(&(v as u32).to_be_bytes());
    }
    /// Goes to `to`, or notes in `slot` that something begins here.
    fn begin(&mut self, to: u32, slot: usize) -> Res {
        match self.from {
            Some(b) if to as usize > b.len() => return err("cut off: a part of it begins behind its end"),
            Some(_) => self.at = to as usize,
            None => self.put(slot, self.out.len()),
        }
        Ok(())
    }
}

type Pass = fn(&mut Dna, &mut Io) -> Res;
const PARTS: [(&str, Pass); 8] = [
    ("description", Dna::description),
    ("definition", Dna::definition),
    ("controls", Dna::controls),
    ("joint matrix", Dna::matrix),
    ("shape channels", Dna::channels),
    ("maps", Dna::animated),
    ("meshes", Dna::geometry),
    ("turns", Dna::senses),
];
/// The layers of a file since 2.2, and which of [`PARTS`] lie in each.
const LAYERS: [(&[u8; 4], usize, usize); 5] =
    [(b"desc", 0, 1), (b"defn", 1, 2), (b"bhvr", 2, 6), (b"geom", 6, 7), (b"dsce", 7, 8)];
/// The axes of each order of turns, the first first.
const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

impl Dna {
    /// Reads a file.
    pub fn read(b: &[u8]) -> Result<Dna, Error> {
        let mut d = Dna::default();
        d.pass(&mut Io { from: Some(b), at: 0, out: vec![], part: "head" })?;
        d.check()?;
        Ok(d)
    }

    /// Writes it as a file of its version (2.4 when it has none).
    pub fn write(&self) -> Vec<u8> {
        let mut d = self.clone();
        if d.version[0] != 2 || d.version[1] == 0 {
            d.version = [2, 4];
        }
        d.turns[1..].iter_mut().filter(|s| **s == 0).for_each(|s| *s = 1);
        let mut s = Io { from: None, at: 0, out: vec![], part: "head" };
        // only what is read can fail
        d.pass(&mut s).unwrap_or_default();
        s.out
    }

    fn pass(&mut self, s: &mut Io) -> Res {
        if s.raw(*b"DNA").ok() != Some(*b"DNA") {
            return err("not a .dna file");
        }
        self.version.iter_mut().try_for_each(|v| s.u16(v))?;
        let [a, b] = self.version;
        if a != 2 || b == 0 {
            return err(format!("version {a}.{b} of .dna files is not one Kiln reads (2.1 and later)"));
        }
        let table = s.here();
        if b == 1 {
            let mut at = [0; 8];
            at.iter_mut().try_for_each(|v| s.u32(v))?;
            for (i, (name, pass)) in PARTS[..7].iter().enumerate() {
                // number 2 of the table stands for controls to maps together
                let slot = if i < 2 { i } else { i + 1 };
                if i == 2 && s.from.is_none() {
                    s.put(table + 8, s.here());
                }
                s.begin(at[slot], table + 4 * slot)?;
                s.part = name;
                pass(self, s)?;
            }
            return s.raw(*b"AND").map(|_| ());
        }
        // the last layer came with 2.7
        let mine = &LAYERS[..if b < 7 { 4 } else { 5 }];
        let mut index: Vec<[u32; 4]> = mine.iter().map(|l| [u32::from_be_bytes(*l.0), 0x1_0001, 0, 0]).collect();
        s.list(&mut index, 16, |s, e| e.iter_mut().try_for_each(|v| s.u32(v)))?;
        for (i, [id, version, at, _]) in index.into_iter().enumerate() {
            let (id, major) = (id.to_be_bytes(), version >> 16);
            let Some(&(_, from, to)) = LAYERS.iter().find(|l| *l.0 == id && major == 1) else {
                self.skipped.push(format!("{} {major}.{}", String::from_utf8_lossy(&id), version & 0xffff));
                continue;
            };
            let slot = table + 4 + 16 * i + 8;
            s.begin(at, slot)?;
            let start = s.here();
            for (name, pass) in &PARTS[from..to] {
                s.part = name;
                pass(self, s)?;
            }
            if s.from.is_none() {
                s.put(slot + 4, s.here() - start);
            }
        }
        Ok(())
    }

    fn description(&mut self, s: &mut Io) -> Res {
        s.text(&mut self.name)?;
        self.kind.iter_mut().try_for_each(|v| s.u16(v))?;
        s.list(&mut self.meta, 8, |s, m| s.text(&mut m.0).and_then(|()| s.text(&mut m.1)))?;
        self.units.iter_mut().chain(&mut self.axes).chain(&mut self.levels).try_for_each(|v| s.u16(v))?;
        self.words.iter_mut().try_for_each(|w| s.text(w))
    }

    fn definition(&mut self, s: &mut Io) -> Res {
        for l in &mut self.lods {
            s.u16s(&mut l.rows)?;
            s.list(&mut l.lists, 4, Io::u16s)?;
        }
        for names in [&mut self.gui, &mut self.raw, &mut self.joints, &mut self.shapes, &mut self.maps, &mut self.meshes] {
            s.list(names, 4, Io::text)?;
        }
        self.mesh_shapes.iter_mut().try_for_each(|v| s.u16s(v))?;
        s.u16s(&mut self.parents)?;
        self.rest.iter_mut().try_for_each(|v| s.v3s(v))
    }

    fn controls(&mut self, s: &mut Io) -> Res {
        s.u16(&mut self.psds)?;
        s.lines(&mut self.from_gui)?;
        s.u16s(&mut self.psd_rows)?;
        s.u16s(&mut self.psd_cols)?;
        s.f32s(&mut self.psd_values)
    }

    fn matrix(&mut self, s: &mut Io) -> Res {
        self.size.iter_mut().try_for_each(|v| s.u16(v))?;
        s.list(&mut self.groups, 20, |s, g| {
            [&mut g.rows, &mut g.from, &mut g.to].into_iter().try_for_each(|v| s.u16s(v))?;
            s.f32s(&mut g.values)?;
            s.u16s(&mut g.joints)
        })
    }

    fn channels(&mut self, s: &mut Io) -> Res {
        [&mut self.shape_rows, &mut self.shape_from, &mut self.shape_to].into_iter().try_for_each(|v| s.u16s(v))
    }

    fn animated(&mut self, s: &mut Io) -> Res {
        s.u16s(&mut self.map_rows)?;
        s.lines(&mut self.map_lines)
    }

    fn geometry(&mut self, s: &mut Io) -> Res {
        let old = self.version[1] == 1;
        s.list(&mut self.shells, 50, |s, m| {
            // 2.1 says where the next mesh begins, later files how long this one is
            let (slot, mut end) = (s.here(), 0);
            s.u32(&mut end)?;
            let base = if old { 0 } else { s.here() };
            s.v3s(&mut m.pos)?;
            m.uv.iter_mut().try_for_each(|v| s.f32s(v))?;
            s.v3s(&mut m.nor)?;
            m.corners.iter_mut().try_for_each(|v| s.u32s(v))?;
            s.list(&mut m.faces, 4, Io::u32s)?;
            s.u16(&mut m.most)?;
            s.list(&mut m.skin, 8, |s, w| s.f32s(&mut w.0).and_then(|()| s.u16s(&mut w.1)))?;
            s.list(&mut m.targets, 18, |s, t| {
                s.v3s(&mut t.moves)?;
                s.u32s(&mut t.points)?;
                s.u16(&mut t.channel)
            })?;
            let next = base + end as usize;
            match s.from {
                None => s.put(slot, s.here() - base),
                Some(b) if next < s.at || next > b.len() => return err("a mesh is longer than the file says"),
                Some(_) => s.at = next,
            }
            Ok(())
        })
    }

    fn senses(&mut self, s: &mut Io) -> Res {
        self.turns.iter_mut().try_for_each(|v| s.u32(v))?;
        if self.version[1] > 7 { s.raw([self.clock]).map(|b| self.clock = b[0]) } else { Ok(()) }
    }

    /// Whether everything a mesh or a joint names is there.
    fn check(&self) -> Res {
        let n = self.joints.len();
        if n > MOST_JOINTS {
            return err(format!("{n} joints are more than the {MOST_JOINTS} Kiln takes"));
        }
        if self.turns[0] as usize >= ORDERS.len() {
            return err(format!("order {} of the turns is not known", self.turns[0]));
        }
        if [self.parents.len(), self.rest[0].len(), self.rest[1].len()] != [n; 3] {
            return err(format!("its {n} joints do not all have a parent and a place"));
        }
        for i in 0..n {
            let mut at = i;
            // up to a root in fewer steps than there are joints
            if !(0..n).any(|_| {
                let up = usize::from(self.parents[at]);
                let root = up == at || up >= n;
                at = up.min(n - 1);
                root
            }) {
                return err(format!("joint {} hangs on itself", self.joints[i]));
            }
        }
        if self.shells.len() != self.meshes.len() {
            return err(format!("{} meshes and {} names for them", self.shells.len(), self.meshes.len()));
        }
        for (m, name) in self.shells.iter().zip(&self.meshes) {
            let all = |v: &[u32], n: usize| v.iter().all(|i| (*i as usize) < n);
            let [p, t, o] = &m.corners;
            let whole = m.uv[0].len() == m.uv[1].len()
                && [t.len(), o.len()] == [p.len(); 2]
                && all(p, m.pos.len())
                && all(t, m.uv[0].len())
                && all(o, m.nor.len())
                && m.faces.iter().all(|f| all(f, p.len()))
                && (m.skin.is_empty() || m.skin.len() == m.pos.len())
                && m.skin.iter().all(|w| w.0.len() == w.1.len() && w.1.iter().all(|j| usize::from(*j) < n))
                && m.targets.iter().all(|t| {
                    t.moves.len() == t.points.len() && all(&t.points, m.pos.len()) && usize::from(t.channel) < self.shapes.len()
                });
            if !whole {
                return err(format!("mesh {name} names points, joints or shapes that are not there"));
            }
        }
        Ok(())
    }

    /// From the axes and the unit of the file to glTF's. `scale`: metres of one unit, when it is not what the file says.
    pub(crate) fn space(&self, scale: Option<f64>) -> Result<Space, Error> {
        let to = self.axes.map(|w| std::array::from_fn(|k| if usize::from(w / 2) == k { 1.0 - f32::from(w % 2) * 2.0 } else { 0.0 }));
        let hand = dot(cross(to[0], to[1]), to[2]);
        if hand == 0.0 {
            return err(format!("its axes {:?} do not span a space", self.axes));
        }
        let size = scale.map_or(if self.units[0] == 0 { 0.01 } else { 1.0 }, |s| s as f32);
        Ok(Space { to, hand, size, turns: self.turns, radians: self.units[1] != 0 })
    }

    /// The joints at rest, or as `face` moves them.
    pub(crate) fn bones(&self, sp: &Space, face: Option<&Face>) -> Vec<Node> {
        self.joints.iter().enumerate().map(|(i, name)| {
            let up = usize::from(self.parents[i]);
            let parent = (up != i && up < self.joints.len()).then_some(up);
            let mut n = Node { parent, t: sp.place(self.rest[0][i]), r: sp.turn(self.rest[1][i]), ..Node::new(name) };
            if let Some([x, y, z, a, b, c, size @ ..]) = face.and_then(|f| f.joints.get(i)).copied() {
                let by = sp.place([x, y, z]);
                n.t = std::array::from_fn(|k| n.t[k] + by[k]);
                n.r = qmul(n.r.map(f64::from), sp.turn([a, b, c]).map(f64::from)).map(|x| x as f32);
                n.s = std::array::from_fn(|k| 1.0 + (0..3).map(|i| sp.to[i][k].abs() * size[i]).sum::<f32>());
            }
            n
        }).collect()
    }

    /// Puts the meshes of the finest level into `m` at rest, each with a plain material. Without `all` the wet films over the
    /// eyes and the teeth stay out: without a clear material they hide what is below.
    pub(crate) fn put(&self, sp: &Space, m: &mut Model, all: bool) -> Vec<Part<'_>> {
        let levels = &self.lods[3];
        let every: Vec<u16> = (0..self.shells.len() as u16).collect();
        let finest = levels.rows.first().and_then(|r| levels.lists.get(usize::from(*r))).unwrap_or(&every);
        let (mut parts, mut out) = (vec![], vec![]);
        for (x, name) in finest.iter().filter_map(|i| self.shells.get(usize::from(*i)).zip(self.meshes.get(usize::from(*i)))) {
            let word = name.to_lowercase();
            if !all && FILMS.iter().any(|f| word.contains(f)) {
                out.push(name.as_str());
                continue;
            }
            let mut p = Prim { mat: Some(m.mats.len()), ..Default::default() };
            // a point of ours for each point, texture place and normal that come together
            let mut of: Vec<[usize; 3]> = vec![];
            let mut seen = HashMap::new();
            for f in &x.faces {
                let ring: Vec<u32> = f.iter().map(|c| {
                    let k = [0, 1, 2].map(|k| x.corners[k][*c as usize] as usize);
                    *seen.entry(k).or_insert_with(|| {
                        of.push(k);
                        of.len() as u32 - 1
                    })
                }).collect();
                let at: Vec<V3> = ring.iter().map(|i| x.pos[of[*i as usize][0]]).collect();
                for [a, b, c] in triangles(&at) {
                    let t = if (sp.hand < 0.0) == (self.clock == 1) { [a, b, c] } else { [a, c, b] };
                    p.idx.extend(t.map(|i| ring[i]));
                }
            }
            if p.idx.is_empty() {
                continue;
            }
            p.pos = of.iter().map(|k| sp.place(x.pos[k[0]])).collect();
            p.uv = of.iter().map(|k| [x.uv[0][k[1]], 1.0 - x.uv[1][k[1]]]).collect();
            p.nor = of.iter().map(|k| unit(sp.dir(x.nor[k[2]]))).collect();
            m.nodes.push(Node { mesh: Some(m.meshes.len()), ..Node::new(name) });
            m.mats.push(Mat::new(name));
            m.meshes.push(Mesh { name: name.clone(), prims: vec![p], ..Default::default() });
            parts.push((x, of));
        }
        if !out.is_empty() {
            m.notes.push(format!("wet films left out: {}; bones=true brings them", out.join(", ")));
        }
        m.notes.push("no pictures in the file: its materials need colours or textures".into());
        if levels.rows.len() > 1 {
            m.notes.push(format!("the finest of its {} levels of detail", levels.rows.len()));
        }
        if !self.skipped.is_empty() {
            m.notes.push(format!("parts left out: {}", self.skipped.join(", ")));
        }
        parts
    }

    /// The figure at rest, at its finest level: bones, meshes with their shape keys, and a plain material for each mesh.
    /// `scale`: metres of one unit, when it is not what the file says.
    pub fn model(&self, scale: Option<f64>) -> Result<Model, Error> {
        let sp = self.space(scale)?;
        let mut m = Model { nodes: self.bones(&sp, None), ..Default::default() };
        let first = m.nodes.len();
        if first > 0 {
            let ibm = (0..first).map(|j| {
                let r = inverse(&m.world(j));
                std::array::from_fn(|i| r[i % 4][i / 4] as f32)
            });
            m.skins.push(Skin { name: self.name.clone(), ibm: ibm.collect(), joints: (0..first).collect() });
        }
        let (mut most, mut lost) = (0, 0f32);
        for (k, (x, of)) in self.put(&sp, &mut m, true).into_iter().enumerate() {
            let hold: Vec<([u16; 4], [f32; 4])> = x.skin.iter().map(|(w, j)| {
                let mut v: Vec<(f32, u16)> = w.iter().copied().zip(j.iter().copied()).collect();
                v.sort_by(|a, b| b.0.total_cmp(&a.0));
                most = most.max(v.len());
                let sum = |v: &[(f32, u16)]| v.iter().map(|v| v.0).sum::<f32>();
                let all = sum(&v);
                v.resize(4, (0.0, 0));
                let kept = sum(&v);
                if kept <= 0.0 {
                    return ([0; 4], [1.0, 0.0, 0.0, 0.0]);
                }
                lost = lost.max(1.0 - kept / all);
                ([0, 1, 2, 3].map(|i| v[i].1), [0, 1, 2, 3].map(|i| v[i].0 / kept))
            }).collect();
            let mesh = &mut m.meshes[k];
            let p = &mut mesh.prims[0];
            if !hold.is_empty() {
                (p.joints, p.weights) = of.iter().map(|k| hold[k[0]]).unzip();
                m.nodes[first + k].skin = Some(0);
            }
            for t in &x.targets {
                let mut by = vec![[0.0; 3]; x.pos.len()];
                for (i, v) in t.points.iter().zip(&t.moves) {
                    by[*i as usize] = sp.place(*v);
                }
                p.targets.push(of.iter().map(|k| by[k[0]]).collect());
                mesh.targets.push((self.shapes[usize::from(t.channel)].clone(), 0.0));
            }
        }
        if lost > 0.0 {
            let part = lost * 100.0;
            m.notes.push(format!("a point hangs on up to {most} bones; the four strongest stay, at most {part:.0} % of the weight is left out"));
        }
        Ok(m)
    }

    /// The controls of the rig for those of the panel ([`Dna::gui`]).
    pub fn from_panel(&self, gui: &[f32]) -> Vec<f32> {
        self.from_gui.run(gui, self.raw.len())
    }

    /// The face for the controls of the rig ([`Dna::raw`], 0 to 1 each), at the finest level.
    pub fn face(&self, raw: &[f32]) -> Face {
        let n = self.raw.len();
        let mut x = raw.to_vec();
        x.resize(n, 0.0);
        // corrections for several controls at once: the product of these, no correction sees another
        let mut more = vec![None; usize::from(self.psds)];
        for ((r, c), v) in self.psd_rows.iter().zip(&self.psd_cols).zip(&self.psd_values) {
            if let Some(m) = usize::from(*r).checked_sub(n).and_then(|k| more.get_mut(k)) {
                *m = Some(m.unwrap_or(1.0f32) * v * x.get(usize::from(*c)).map_or(0.0, |x| x.clamp(0.0, 1.0)));
            }
        }
        x.extend(more.iter().map(|m| m.unwrap_or(0.0).min(1.0)));
        // what a network would give stays 0
        let get = |i: u16| x.get(usize::from(i)).copied().unwrap_or(0.0);
        let mut f = Face { joints: vec![[0.0; 9]; self.joints.len()], shapes: vec![0.0; self.shapes.len()], maps: vec![] };
        for g in &self.groups {
            let used: Vec<f32> = g.from.iter().map(|c| get(*c)).collect();
            let rows = usize::from(g.rows.first().copied().unwrap_or(0));
            if used.iter().all(|x| *x == 0.0) {
                continue;
            }
            for (to, v) in g.to.iter().zip(g.values.chunks_exact(used.len())).take(rows) {
                if let Some(j) = f.joints.get_mut(usize::from(*to) / 9) {
                    j[usize::from(*to) % 9] = v.iter().zip(&used).map(|(v, x)| v * x).sum();
                }
            }
        }
        let rows = usize::from(self.shape_rows.first().copied().unwrap_or(0));
        for (from, to) in self.shape_from.iter().zip(&self.shape_to).take(rows) {
            if let Some(s) = f.shapes.get_mut(usize::from(*to)) {
                *s = get(*from);
            }
        }
        f.maps = self.map_lines.run(&x, self.maps.len());
        f
    }
}

impl Lines {
    /// The `n` outputs for the inputs `x`, each held between 0 and 1.
    fn run(&self, x: &[f32], n: usize) -> Vec<f32> {
        let mut out = vec![0.0; n];
        let mut done = None;
        for (i, (from, to)) in self.from.iter().zip(&self.to).enumerate() {
            // neighbours with the same input and output are one line, and its first piece that fits counts
            let (Some(x), true) = (x.get(usize::from(*from)), done != Some((from, to))) else { continue };
            let (Some(low), Some(high), Some(slope), Some(cut)) = (self.low.get(i), self.high.get(i), self.slope.get(i), self.cut.get(i)) else { break };
            if (low..=high).contains(&x) {
                if let Some(o) = out.get_mut(usize::from(*to)) {
                    *o += slope * x + cut;
                }
                done = Some((from, to));
            } else {
                done = None;
            }
        }
        out.iter().map(|o: &f32| o.clamp(0.0, 1.0)).collect()
    }
}
