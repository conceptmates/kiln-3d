//! Expressions of a MetaHuman face: its meshes without the rig, in one pose or in a movement.
//!
//! A pose is words and controls of the rig with `+` between them, each with its strength: `smile,0.6+jawOpen,0.3`. Poses
//! that each stand after a frame are a movement: `0:rest 12:smile 40:rest`. There each pose is a shape key, and between two
//! poses there are more where the straight way would cut through the arc of the jaw.
//!
//! ```
//! use kiln_files::dna::Dna;
//! let d = Dna { raw: vec!["CTRL.jawOpen".into(), "CTRL.eyeBlinkL".into(), "CTRL.eyeBlinkR".into()], ..Default::default() };
//! let (poses, _) = d.poses("0:rest 12:blink,0.5+jawOpen,0.3").unwrap();
//! assert_eq!(poses, [(0.0, vec![0.0; 3]), (12.0, vec![0.3, 0.5, 0.5])]);
//! ```
use crate::dna::{Dna, Face, Shell, Space};
use crate::mesh::{cross, dot, sub, unit};
use crate::model::*;
use crate::{err, Error, Opts};
use std::collections::{HashMap, HashSet};

/// What a word does, on both sides of the face.
const WORDS: [(&str, &[(&str, f32)]); 7] = [
    ("rest", &[]),
    ("smile", &[("mouthCornerPull", 0.85), ("eyeCheekRaise", 0.55), ("eyeSquintInner", 0.15), ("mouthDimple", 0.2)]),
    ("laugh", &[("mouthCornerPull", 1.0), ("eyeCheekRaise", 0.8), ("mouthUpperLipRaise", 0.4), ("mouthLowerLipDepress", 0.35), ("jawOpen", 0.35)]),
    ("sad", &[("mouthCornerDepress", 0.55), ("browRaiseIn", 0.7), ("browDown", 0.2), ("jawChinRaise", 0.3)]),
    ("angry", &[("browDown", 0.95), ("eyeSquintInner", 0.5), ("eyeWiden", 0.35), ("mouthLipsTighten", 0.5), ("noseWrinkle", 0.25)]),
    ("surprised", &[("browRaiseIn", 0.8), ("browRaiseOuter", 0.8), ("eyeWiden", 0.7), ("jawOpen", 0.4)]),
    ("blink", &[("eyeBlink", 1.0)]),
];
/// A control has one of these ends for each side, or none.
const SIDES: [&str; 6] = ["l", "r", "ul", "ur", "dl", "dr"];
/// So far the straight way between two shapes may leave the true one, in metres.
const OFF: f32 = 2e-4;
/// More shapes in one movement are refused: each takes as much memory as the meshes.
const MOST: usize = 200;
/// A blend has a key for each frame, but no more than this.
const STEPS: f32 = 64.0;

/// Frames, each with how strong every control is.
pub type Poses = Vec<(f32, Vec<f32>)>;
/// Points of each mesh.
type Shape = Vec<Vec<V3>>;
/// The points of a mesh in the file, and which point, texture place and normal each of ours has.
pub(crate) type Part<'a> = (&'a Shell, Vec<[usize; 3]>);

/// A name without what stands before the dot, without `_`, in small letters.
fn plain(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).replace('_', "").to_lowercase()
}

impl Dna {
    /// The controls ([`Dna::raw`]) of each pose in `text` with its frame, and the controls of its words this face lacks.
    pub fn poses(&self, text: &str) -> Result<(Poses, Vec<String>), Error> {
        let text = text.replace(" +", "+").replace("+ ", "+").replace(", ", ",");
        let words: Vec<&str> = text.split_whitespace().collect();
        let (mut out, mut lacks): (Poses, _) = (vec![], vec![]);
        for w in &words {
            let (at, pose) = match w.split_once(':') {
                Some((f, p)) => (f.parse().ok().filter(|f: &f32| f.is_finite() && *f >= 0.0), p),
                None => ((words.len() == 1).then_some(0.0), *w),
            };
            let at = at.ok_or_else(|| Error(format!("'{w}': a pose after its frame, as in 0:rest 12:smile")))?;
            if let Some(l) = out.last().filter(|l| at <= l.0) {
                return err(format!("'{w}' stands after frame {}: frames go up", l.0));
            }
            out.push((at, self.pose(pose, &mut lacks)?));
        }
        if out.is_empty() {
            return err("an empty pose: smile,0.6+jawOpen,0.3 or 0:rest 12:smile");
        }
        Ok((out, lacks))
    }

    fn pose(&self, text: &str, lacks: &mut Vec<String>) -> Result<Vec<f32>, Error> {
        let mut raw = vec![0.0f32; self.raw.len()];
        for part in text.split('+') {
            let (name, k) = part.split_once(',').unwrap_or((part, "1"));
            let k: f32 = k.parse().ok().filter(|k| (0.0..=1.0).contains(k)).ok_or_else(|| Error(format!("'{part}': the strength is 0 to 1, as in smile,0.6")))?;
            let word = WORDS.iter().find(|w| w.0.eq_ignore_ascii_case(name));
            let mut any = false;
            for (c, v) in word.map_or(&[(name, 1.0)][..], |w| w.1) {
                let on = self.control(c);
                any |= !on.is_empty();
                if on.is_empty() && !lacks.iter().any(|l| l == c) {
                    lacks.push(c.to_string());
                }
                for i in on {
                    raw[i] = (raw[i] + v * k).min(1.0);
                }
            }
            if !any && word.is_none_or(|w| !w.1.is_empty()) {
                let words = WORDS.map(|w| w.0).join(" ");
                return err(match self.near(name) {
                    n if self.raw.is_empty() || n.is_empty() => format!("'{name}': this file has no controls for a face"),
                    n => format!("no control '{name}' in this face; like it: {n}; words: {words}"),
                });
            }
        }
        Ok(raw)
    }

    /// The controls called `name`, or else its sides: `eyeBlink` is `CTRL_expressions.eyeBlinkL` and `..R`.
    fn control(&self, name: &str) -> Vec<usize> {
        let want = plain(name);
        let with = |ends: &[&str]| -> Vec<usize> {
            let fits = |r: &String| plain(r).strip_prefix(&want).is_some_and(|e| ends.contains(&e));
            (0..self.raw.len()).filter(|i| fits(&self.raw[*i])).collect()
        };
        let whole = with(&[""]);
        if whole.is_empty() { with(&SIDES) } else { whole }
    }

    /// The controls most like `name`, without their sides.
    fn near(&self, name: &str) -> String {
        let want = plain(name);
        let mut seen = HashSet::new();
        let mut all: Vec<(usize, &str)> = vec![];
        for r in &self.raw {
            let n = r.rsplit('.').next().unwrap_or(r);
            let n = n.strip_suffix(['L', 'R']).unwrap_or(n);
            if seen.insert(n) {
                let p = plain(n);
                all.push((want.as_bytes().windows(3).filter(|w| p.as_bytes().windows(3).any(|x| x == *w)).count(), n));
            }
        }
        all.sort_by_key(|a| std::cmp::Reverse(a.0));
        all.iter().take(6).map(|a| a.1).collect::<Vec<_>>().join(", ")
    }

    /// The meshes without bones: at rest, in a pose, or with a clip that moves them through several (`o.face`).
    pub(crate) fn meshes_only(&self, o: &Opts) -> Result<Model, Error> {
        let sp = self.space(o.scale)?;
        let mut m = Model::default();
        // before the meshes: a wrong word shall not wait for them
        let (poses, lacks) = if o.face.is_empty() { Default::default() } else { self.poses(&o.face)? };
        let parts = self.put(&sp, &mut m, false);
        if !lacks.is_empty() {
            m.notes.insert(0, format!("no control {} in this face: left out", lacks.join(", ")));
        }
        if poses.is_empty() {
            return Ok(m);
        }
        let nodes = Model { nodes: self.bones(&sp, None), ..Default::default() };
        let back: Vec<_> = (0..nodes.nodes.len()).map(|j| inverse(&nodes.world(j))).collect();
        let shape = |raw: &[f32]| self.bend(&sp, &parts, &back, &self.face(raw));
        let rest = shape(&vec![0.0; self.raw.len()]);
        let flat: Vec<Vec<V3>> = parts.iter().zip(&rest).map(|(p, r)| smooth(p.0, r)).collect();
        // points and normals of mesh `k` in a shape, ours
        let ours = |k: usize, s: &Shape| -> (Vec<V3>, Vec<V3>) {
            let (x, of) = &parts[k];
            let now = smooth(x, &s[k]);
            let nor = of.iter().map(|[p, _, n]| along(sp.dir(x.nor[*n]), flat[k][*p], now[*p]));
            (of.iter().map(|i| s[k][i[0]]).collect(), nor.collect())
        };
        if let [(_, raw)] = &poses[..] {
            let s = shape(raw);
            for (k, mesh) in m.meshes.iter_mut().enumerate() {
                (mesh.prims[0].pos, mesh.prims[0].nor) = ours(k, &s);
            }
            return Ok(m);
        }

        // the shapes, and for each blend which of them it goes through, with how far it is there
        let mut all = Shapes { of: HashMap::new(), list: vec![], shape: &shape };
        let mut ways: Vec<Vec<(f32, usize)>> = vec![];
        for p in poses.windows(2) {
            let (a, b) = (&p[0].1, &p[1].1);
            let mut way = vec![(0.0, all.get(a)?)];
            if a != b {
                all.between((0.0, a), (1.0, b), 3, &mut way)?;
            }
            way.push((1.0, all.get(b)?));
            ways.push(way);
        }
        let still = all.of.get(&bits(&vec![0.0; self.raw.len()])).copied();
        let mut rows = vec![];
        for (p, way) in poses.windows(2).zip(&ways) {
            let (from, to) = (p[0].0, p[1].0);
            let n = if way[0].1 == way[1].1 { 1.0 } else { (to - from).ceil().clamp(1.0, STEPS) };
            for i in 0..=n as usize {
                let u = i as f32 / n;
                // slow at both ends, as a face moves
                let s = u * u * (3.0 - 2.0 * u);
                let k = way.windows(2).position(|w| s <= w[1].0).unwrap_or(way.len() - 2);
                let ((s0, a), (s1, b)) = (way[k], way[k + 1]);
                let t = (s - s0) / (s1 - s0);
                let mut w = vec![0.0; all.list.len()];
                w[a] += 1.0 - t;
                w[b] += t;
                if i > 0 || rows.is_empty() {
                    rows.push(((from + (to - from) * u) / o.fps.unwrap_or(30.0), w));
                }
            }
        }
        if let Some(i) = still {
            rows.iter_mut().for_each(|r| {
                r.1.remove(i);
            });
        }
        let shapes = std::mem::take(&mut all.list);
        let mut clip = Clip { name: "face".into(), tracks: vec![] };
        for (k, p) in m.meshes.iter_mut().enumerate().take(parts.len()) {
            let (pos, nor) = ours(k, &rest);
            let moved = |s: &Shape| {
                let (p, n) = ours(k, s);
                let less = |a: Vec<V3>, b: &[V3]| a.into_iter().zip(b).map(|(a, b)| sub(a, *b)).collect::<Vec<_>>();
                (less(p, &pos), less(n, &nor))
            };
            let used = shapes.iter().enumerate().filter(|s| Some(s.0) != still);
            let (at, by): (Vec<_>, Vec<_>) = used.map(|s| moved(s.1)).unzip();
            if at.iter().flatten().any(|v| *v != [0.0; 3]) {
                p.targets = (1..=at.len()).map(|i| (format!("f{i}"), 0.0)).collect();
                clip.tracks.push((k, Keys::Shape(rows.clone())));
                (p.prims[0].targets, p.prims[0].target_nor) = (at, by);
            }
            (p.prims[0].pos, p.prims[0].nor) = (pos, nor);
        }
        if !clip.tracks.is_empty() {
            m.clips.push(clip);
        }
        Ok(m)
    }

    /// The points of the meshes as the face moves them, in metres in glTF's space. All bones of a point count.
    fn bend(&self, sp: &Space, parts: &[Part], back: &[[[f64; 4]; 4]], face: &Face) -> Shape {
        let now = Model { nodes: self.bones(sp, Some(face)), ..Default::default() };
        let by: Vec<_> = back.iter().enumerate().map(|(j, b)| mul(&now.world(j), b)).collect();
        parts.iter().map(|(x, _)| {
            let mut at = x.pos.clone();
            for t in &x.targets {
                let w = face.shapes.get(usize::from(t.channel)).copied().unwrap_or(0.0);
                if w != 0.0 {
                    for (i, v) in t.points.iter().zip(&t.moves) {
                        at[*i as usize] = std::array::from_fn(|k| at[*i as usize][k] + w * v[k]);
                    }
                }
            }
            at.iter().enumerate().map(|(i, v)| {
                let v = sp.place(*v);
                let on = x.skin.get(i).map_or(&[][..], |s| &s.0);
                let all: f32 = on.iter().sum();
                if all <= 0.0 {
                    return v;
                }
                let mut p = [0.0f64; 3];
                for (w, j) in on.iter().zip(&x.skin[i].1) {
                    let (m, w) = (&by[usize::from(*j)], f64::from(w / all));
                    for (p, m) in p.iter_mut().zip(m) {
                        *p += w * (m[0] * f64::from(v[0]) + m[1] * f64::from(v[1]) + m[2] * f64::from(v[2]) + m[3]);
                    }
                }
                p.map(|x| x as f32)
            }).collect()
        }).collect()
    }
}

/// The shapes a movement goes through, each once.
struct Shapes<'a> {
    of: HashMap<Vec<u32>, usize>,
    list: Vec<Shape>,
    shape: &'a dyn Fn(&[f32]) -> Shape,
}

fn bits(raw: &[f32]) -> Vec<u32> {
    raw.iter().map(|x| (x + 0.0).to_bits()).collect()
}

impl Shapes<'_> {
    fn get(&mut self, raw: &[f32]) -> Result<usize, Error> {
        if let Some(i) = self.of.get(&bits(raw)) {
            return Ok(*i);
        }
        if self.list.len() > MOST {
            return err(format!("more than {MOST} shapes: repeat poses, or split the movement over two scenes"));
        }
        self.list.push((self.shape)(raw));
        self.of.insert(bits(raw), self.list.len() - 1);
        Ok(self.list.len() - 1)
    }

    /// Adds to `way` the shapes between `a` and `b`, not these two: the middle, and more, where the straight way is off.
    fn between(&mut self, a: (f32, &[f32]), b: (f32, &[f32]), deep: u32, way: &mut Vec<(f32, usize)>) -> Result<(), Error> {
        if deep == 0 {
            return Ok(());
        }
        let raw: Vec<f32> = a.1.iter().zip(b.1).map(|(a, b)| (a + b) / 2.0).collect();
        let (i, j) = (self.get(a.1)?, self.get(b.1)?);
        let known = self.of.contains_key(&bits(&raw));
        let m = self.get(&raw)?;
        let far = |k: usize| {
            let [a, b, m] = [i, j, m].map(|s| &self.list[s][k]);
            a.iter().zip(b).zip(m).map(|((a, b), m)| (0..3).map(|k| (m[k] - (a[k] + b[k]) / 2.0).powi(2)).sum::<f32>()).fold(0.0, f32::max)
        };
        if (0..self.list[m].len()).map(far).fold(0.0, f32::max) <= OFF * OFF {
            if !known && m == self.list.len() - 1 {
                // only a look
                self.list.pop();
                self.of.remove(&bits(&raw));
            }
            return Ok(());
        }
        let at = (a.0 + b.0) / 2.0;
        self.between(a, (at, &raw), deep - 1, way)?;
        way.push((at, m));
        self.between((at, &raw), b, deep - 1, way)
    }
}

/// Of each point the sum of the ways its faces look.
fn smooth(x: &Shell, p: &[V3]) -> Vec<V3> {
    let mut n = vec![[0.0f32; 3]; p.len()];
    for f in &x.faces {
        let at = |c: &u32| x.corners[0][*c as usize] as usize;
        let Some(o) = f.first().map(|c| p[at(c)]) else { continue };
        let mut s = [0.0; 3];
        for c in f.windows(2) {
            let v = cross(sub(p[at(&c[0])], o), sub(p[at(&c[1])], o));
            s = std::array::from_fn(|k| s[k] + v[k]);
        }
        for c in f {
            let n = &mut n[at(c)];
            *n = std::array::from_fn(|k| n[k] + s[k]);
        }
    }
    n
}

/// The normal `n`, turned the shortest way that takes `a` to `b`.
fn along(n: V3, a: V3, b: V3) -> V3 {
    let (a, b) = (unit(a), unit(b));
    let c = dot(a, b);
    if a == b || c < -0.99 {
        return unit(n);
    }
    let x = cross(a, b);
    let y = cross(x, n);
    let z = cross(x, y);
    unit(std::array::from_fn(|k| n[k] + y[k] + z[k] / (1.0 + c)))
}

/// Of a matrix that only turns and moves.
pub(crate) fn inverse(m: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let [x, y, z, _] = m;
    let row = |k: usize| [x[k], y[k], z[k], -(x[k] * x[3] + y[k] * y[3] + z[k] * z[3])];
    [row(0), row(1), row(2), [0.0, 0.0, 0.0, 1.0]]
}
