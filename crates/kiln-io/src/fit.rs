//! How large the pictures on things have to be: as large as the nearest camera of the take shows them, and no larger.
//!
//! [`fit`] looks at every material with pictures: how many metres one covers, and how near a camera comes to what it is on,
//! over the whole timeline. So a picture has one size for a whole take, whatever part of it is drawn. The size goes to the
//! renderer in `extras.kiln_most`, the longest side in pixels; a material without it keeps the usual size, [`USUAL`].
use crate::geo::Src;
use crate::glb::Assets;
use kiln_ir::math::{mat4_affine_inverse, mat4_mul, mat4_point, Mat4};
use kiln_ir::{Id, MatArg, Material, MeshData, MeshInst, MeshSrc, ObjKind, Object, Proj, Scene, Tex, TexSlot, Track};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// The word in the extras of a material.
pub const MOST: &str = "kiln_most";
/// Longest side of a picture nobody measured, and of one that cannot be measured.
pub const USUAL: u32 = 1024;
/// The smallest and the largest that a picture is made.
const SIZES: [u32; 2] = [256, 4096];
/// Pixels of a picture for one of the screen at the nearest place: a tenth too few is not to be seen, and twice the size is
/// four times the memory. Below the usual size there are more: a path traced frame reads the picture as it is and blurs what
/// is too fine by itself, so that costs memory alone.
const ENOUGH: f64 = 0.9;
const PLENTY: f64 = 2.0;
/// Bytes that all pictures together may take on the card beyond their usual size.
const ROOM: u64 = 300 << 20;
/// Above so many triangles of one mesh only some of them are looked at.
const EXACT: usize = 100_000;
/// Triangles that follow each other in a mesh lie side by side: so many are ruled out together, and so many groups of them.
const GROUP: usize = 64;
/// Bytes of measured meshes that stay for the next look at the scene.
const KEPT: usize = 256 << 20;
/// Looks of a camera at an object or a triangle in one scene; what is left then keeps the usual size.
const WORK: usize = 5_000_000;

/// Where the pictures of the library lie in a project.
pub const LIBRARY: &str = "assets/polyhaven/";

/// What was found for one material.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub mat: String,
    /// The largest of its files, and its longest side.
    pub src: String,
    pub file: u32,
    /// Pixels a picture would need where a camera sees it nearest; 0 where nothing could be measured.
    pub want: f32,
    /// Longest side it gets.
    pub most: u32,
}

/// A camera place.
struct View {
    frame: f32,
    /// From the world into the camera, which looks along -z.
    into: Mat4,
    /// Pixels per metre at one metre; orthographic: minus pixels per metre.
    px: f64,
    /// Half the picture, across and up, one metre away; 0 = it sees all around.
    half: [f64; 2],
}

impl View {
    /// Whether some of a ball around `c`, in the camera's own space, is in the picture.
    fn sees(&self, c: [f64; 3], r: f64) -> bool {
        self.half[0] <= 0.0
            || c[2] < r && (0..2).all(|k| c[k].abs() + c[2] * self.half[k] <= r * self.half[k].hypot(1.0))
    }

    /// Pixels per metre at so many metres.
    fn dense(&self, far: f64) -> f64 {
        if self.px < 0.0 { -self.px } else { self.px / far.max(0.02) }
    }
}

type Tri = [[f64; 3]; 3];

fn far(p: [f64; 3]) -> f64 {
    p.iter().map(|x| x * x).sum::<f64>().sqrt()
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|k| a[k] - b[k])
}

/// `a` and so much of `v`.
fn on(a: [f64; 3], v: [f64; 3], s: f64) -> [f64; 3] {
    [0, 1, 2].map(|k| a[k] + v[k] * s)
}

/// Metres from the camera to the nearest place on a triangle (in the camera's own space): of the part that is in the
/// picture (`seen`), or of all of it. `f64::MAX` where there is none.
fn near(v: &View, t: &Tri, seen: bool) -> f64 {
    let mut p = t.to_vec();
    if seen && v.half[0] > 0.0 {
        for (k, way) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
            // over 0 on the inner side of this edge of the picture
            let side = |q: &[f64; 3]| way * q[k] - v.half[k] * q[2];
            if p.iter().all(|q| side(q) >= 0.0) {
                continue;
            }
            let mut o = Vec::with_capacity(p.len() + 1);
            for (i, a) in p.iter().enumerate() {
                let b = &p[(i + 1) % p.len()];
                let (x, y) = (side(a), side(b));
                if x >= 0.0 {
                    o.push(*a);
                }
                if (x >= 0.0) != (y >= 0.0) {
                    o.push(on(*a, sub(*b, *a), x / (x - y)));
                }
            }
            p = o;
            if p.is_empty() {
                return f64::MAX;
            }
        }
    }
    // the nearest place of its edges, or straight ahead of it when that is inside
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let (mut best, mut inside) = (f64::MAX, far(n) > 0.0);
    for (i, a) in p.iter().enumerate() {
        let e = sub(p[(i + 1) % p.len()], *a);
        let s = if dot(e, e) > 0.0 { (-dot(*a, e) / dot(e, e)).clamp(0.0, 1.0) } else { 0.0 };
        best = best.min(far(on(*a, e, s)));
        inside &= dot(cross(*a, e), n) >= 0.0;
    }
    if inside { dot(p[0], n).abs() / far(n) } else { best }
}

/// The ball around some points.
#[derive(Clone, Copy)]
struct Ball {
    mid: [f64; 3],
    r: f64,
}

impl Ball {
    fn around(t: &[Tri]) -> Ball {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for q in t.iter().flatten() {
            (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(q[k]), hi[k].max(q[k])));
        }
        Ball { mid: on(lo, sub(hi, lo), 0.5), r: far(sub(hi, lo)) / 2.0 }
    }

    /// In the space of `m`, which makes things at most `large` times larger.
    fn seen(self, m: &Mat4, large: f64) -> Ball {
        Ball { mid: mat4_point(m, self.mid), r: self.r * large }
    }
}

/// One material slot of a mesh, in the mesh's own space.
pub(crate) struct Part {
    tris: Vec<Tri>,
    /// Around each [`GROUP`] of them, around each [`GROUP`] of those, and around all.
    groups: Vec<Ball>,
    heaps: Vec<Ball>,
    all: Ball,
    /// Area, and the area of its UVs.
    area: f64,
    uv: f64,
}

/// Metres from the camera to the nearest place of `p` that is nearer than `best`; `m` takes it into the camera's space and
/// makes it at most `large` times larger. See [`near`].
fn nearest(p: &Part, m: &Mat4, large: f64, v: &View, seen: bool, mut best: f64, work: &mut usize) -> f64 {
    let may = |b: &Ball| {
        let b = b.seen(m, large);
        let d = far(b.mid) - b.r;
        (d < best && (!seen || v.sees(b.mid, b.r))).then_some(d)
    };
    let mut groups: Vec<(f64, usize)> = vec![];
    *work += p.heaps.len();
    for (h, some) in p.groups.chunks(GROUP).enumerate() {
        if may(&p.heaps[h]).is_some() {
            *work += some.len();
            groups.extend(some.iter().enumerate().filter_map(|(i, b)| Some((may(b)?, h * GROUP + i))));
        }
    }
    groups.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (d, i) in groups {
        if d >= best {
            break;
        }
        let t = &p.tris[i * GROUP..p.tris.len().min((i + 1) * GROUP)];
        *work += t.len();
        best = t.iter().map(|t| near(v, &t.map(|q| mat4_point(m, q)), seen)).fold(best, f64::min);
    }
    best
}

fn parts(d: &MeshData) -> Vec<Part> {
    let mut o = vec![];
    for p in &d.prims {
        let n = p.positions.len();
        let mut part = Part { tris: vec![], groups: vec![], heaps: vec![], all: Ball { mid: [0.0; 3], r: 0.0 }, area: 0.0, uv: 0.0 };
        if p.mode == 4 && p.uv0.len() == n {
            let all: Vec<u32> = if p.indices.is_empty() { (0..n as u32).collect() } else { p.indices.clone() };
            let step = (all.len() / 3).div_ceil(EXACT).max(1);
            for t in all
                .as_chunks::<3>()
                .0
                .iter()
                .step_by(step)
                .filter(|t| t.iter().all(|i| (*i as usize) < n))
            {
                let q = [0, 1, 2].map(|k| p.positions[t[k] as usize].map(f64::from));
                let u = [0, 1, 2].map(|k| p.uv0[t[k] as usize].map(f64::from));
                part.area += area(&q);
                part.uv += ((u[1][0] - u[0][0]) * (u[2][1] - u[0][1]) - (u[1][1] - u[0][1]) * (u[2][0] - u[0][0])).abs() / 2.0;
                part.tris.push(q);
            }
            if !part.tris.is_empty() {
                part.all = Ball::around(&part.tris);
                part.groups = part.tris.chunks(GROUP).map(Ball::around).collect();
                part.heaps = part.tris.chunks(GROUP * GROUP).map(Ball::around).collect();
            }
        }
        o.push(part);
    }
    o
}

fn area(t: &Tri) -> f64 {
    far(cross(sub(t[1], t[0]), sub(t[2], t[0]))) / 2.0
}

/// How often the pictures of `m` repeat over one unit of its UVs, where they repeat least; none where that cannot be told:
/// other UVs than the first, a graph that bends them.
fn repeats(m: &Material) -> Option<f64> {
    let mut o = f64::MAX;
    for t in m.tex.iter().filter(|t| t.slot != TexSlot::Height) {
        if t.uv != 0 {
            return None;
        }
        o = o.min(t.xf.map_or(1.0, |x| f64::from((x.scale[0] * x.scale[1]).abs()).sqrt()));
    }
    if let Some(g) = &m.graph {
        let g = kiln_mat::with_pictures(g, m);
        // per node: how often what it gives repeats over one unit of the UVs; 0 = the same all over, or in steps
        let mut each: Vec<Option<f64>> = vec![];
        for n in &g.nodes {
            let of = |a: &MatArg| match a {
                MatArg::N { node, .. } => each[*node as usize],
                _ => Some(0.0),
            };
            let arg = |k: &str| n.arg(k).map_or(Some(0.0), of);
            let steady = |but: &str| n.args.iter().filter(|a| a.0 != but).all(|a| of(&a.1) == Some(0.0));
            // a number written there, or the mean of the two that count
            let number = |k: &str| match n.arg(k) {
                Some(MatArg::F(x)) => Some(f64::from(x.abs())),
                Some(MatArg::V(v)) => Some(f64::from((v[0] * v[1]).abs()).sqrt()),
                _ => None,
            };
            let on = match n.kind.as_str() {
                "uv" => Some(1.0),
                "floor" | "ceil" | "round" | "trunc" | "lt" | "gt" | "compare" | "sign" => Some(0.0),
                "fract" => arg("x"),
                "rotate" if steady("p") => arg("p"),
                "mapping" if steady("p") => arg("p").zip(number("scale")).map(|(a, b)| a * b),
                "add" | "sub" if steady("a") => arg("a"),
                "add" | "sub" if steady("b") => arg("b"),
                "mul" if steady("a") && number("b").is_some() => arg("a").zip(number("b")).map(|(a, b)| a * b),
                "mul" if steady("b") && number("a").is_some() => arg("b").zip(number("a")).map(|(a, b)| a * b),
                "div" if steady("a") && number("b").is_some_and(|b| b > 0.0) => arg("a").zip(number("b")).map(|(a, b)| a / b),
                "add" | "sub" | "mul" | "div" | "vec" | "white" | "min" | "max" | "clamp" | "pow" | "sqrt" | "abs" | "sin" | "cos"
                | "mix" | "map" | "mod" | "length" | "dot"
                    if !n.args.is_empty() && steady("") => Some(0.0),
                _ => None,
            };
            if n.kind == "image" {
                match arg("p") {
                    Some(k) if k > 0.0 => o = o.min(k),
                    // one place of the picture for all of it
                    Some(_) => {}
                    None => return None,
                }
            }
            each.push(on);
        }
    }
    (o < f64::MAX && o > 1e-6).then_some(o)
}

/// The sides of a picture file, from its first bytes.
fn sides(t: &Tex, assets: &mut Assets) -> Option<[u32; 2]> {
    let read = |b: &[u8]| {
        if crate::webp::is_webp(b) {
            return crate::webp::size(b);
        }
        image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok().map(|(w, h)| [w, h])
    };
    if t.src.frag.is_empty() {
        let p = assets.path(&t.src.file);
        if let Ok((w, h)) = image::image_dimensions(&p) {
            return Some([w, h]);
        }
        return read(&std::fs::read(p).ok()?);
    }
    let a = assets.get(&t.src.file).ok()?;
    let crate::glb::Frag::Img(i) = crate::glb::resolve(&a.doc, &t.src.frag).ok()? else { return None };
    read(&a.image(i).ok()?.0)
}

/// `side` halved until neither is over `most`, as the renderer does it.
fn cut(mut side: [u32; 2], most: u32) -> [u32; 2] {
    while side[0].max(side[1]) > most {
        side = side.map(|x| (x / 2).max(1));
    }
    side
}

/// The longest side of a picture of these sides where `want` pixels are needed. `least`: no smaller than that.
fn enough(mut side: [u32; 2], want: f64, least: u32) -> u32 {
    loop {
        let half = side.map(|x| (x / 2).max(1));
        let (long, mean) = (half[0].max(half[1]), (f64::from(half[0]) * f64::from(half[1])).sqrt());
        let need = if long >= USUAL { ENOUGH } else { PLENTY };
        if side[0].max(side[1]) <= SIZES[1] && (long < least || mean < want * need) {
            return side[0].max(side[1]);
        }
        side = half;
    }
}

/// Bytes on the card, with the small copies.
fn bytes(side: [u32; 2]) -> u64 {
    u64::from(side[0]) * u64::from(side[1]) * 16 / 3
}

/// What a material needs.
struct Need {
    /// How often its pictures repeat over one unit of the UVs.
    k: f64,
    want: f64,
    /// Above so many pixels nothing changes any more.
    top: f64,
    /// Something it is on could not be measured.
    unknown: bool,
}

/// Give the pictures of the lowered scene `s` the size that its cameras need. Says what it found for each material whose
/// pictures are larger than the smallest size.
pub fn fit(s: &mut Scene, assets: &mut Assets) -> Vec<Fit> {
    let mut files: HashMap<(String, String), Option<[u32; 2]>> = HashMap::new();
    let mut need: BTreeMap<usize, Need> = BTreeMap::new();
    let mut of: Vec<Vec<(String, String)>> = vec![vec![]; s.materials.len()];
    for (i, m) in s.materials.iter().enumerate() {
        for t in m.tex.iter().filter(|t| t.slot != TexSlot::Height) {
            let key = (t.src.file.clone(), t.src.frag.clone());
            files.entry(key.clone()).or_insert_with(|| sides(t, assets));
            of[i].push(key);
        }
        let large = of[i].iter().filter_map(|f| files[f]).any(|f| f[0].max(f[1]) > SIZES[0]);
        if large && !m.extras.contains_key("kiln_full") && !m.extras.contains_key(MOST) {
            let k = repeats(m);
            let mean = |f: [u32; 2]| (f64::from(f[0]) * f64::from(f[1])).sqrt();
            let top = of[i].iter().filter_map(|f| files[f]).map(mean).fold(0.0, f64::max).min(SIZES[1].into());
            // of the library there may be a larger one, so it is worth to know how much is missing
            let more = if m.tex.iter().any(|t| t.src.file.contains(LIBRARY)) { 4.0 } else { 1.0 };
            need.insert(i, Need { k: k.unwrap_or(1.0), want: 0.0, top: top * more, unknown: k.is_none() });
        }
    }
    if need.is_empty() {
        return vec![];
    }
    measure(s, assets, &mut need);

    // what each gets by itself
    let mut most: BTreeMap<usize, u32> = BTreeMap::new();
    for (i, n) in need.iter().filter(|(_, n)| n.want > 0.0) {
        let least = if n.unknown { USUAL } else { SIZES[0] };
        most.insert(*i, of[*i].iter().filter_map(|f| files[f]).map(|f| enough(f, n.want, least)).max().unwrap_or(USUAL));
    }
    // and all of them together: a picture on several materials is there once, in the largest size one of them asks for
    let says = |m: &Material| m.extras.get(MOST).and_then(|x| x.as_u64()).map_or(USUAL, |x| x as u32);
    let usual: Vec<u32> = s.materials.iter().map(|m| if m.extras.contains_key("kiln_full") { u32::MAX } else { says(m) }).collect();
    let on_card = |most: &BTreeMap<usize, u32>| -> u64 {
        let mut each: HashMap<&(String, String), u32> = HashMap::new();
        for (i, list) in of.iter().enumerate() {
            let m = most.get(&i).copied().unwrap_or(usual[i]);
            for f in list {
                let x = each.entry(f).or_default();
                *x = (*x).max(m);
            }
        }
        each.iter().filter_map(|(f, m)| Some(bytes(cut(files[*f]?, *m)))).sum()
    };
    // from the usual size up, always the one that is the most blurred: so the memory goes where it is seen
    let may = on_card(&BTreeMap::new()) + ROOM;
    let goal = most.clone();
    most.values_mut().for_each(|m| *m = (*m).min(USUAL));
    loop {
        let mut next: Vec<(usize, f64)> = most.iter().filter(|x| *x.1 < goal[x.0]).map(|(i, m)| (*i, need[i].want / f64::from(*m))).collect();
        next.sort_by(|a, b| b.1.total_cmp(&a.1));
        let fits = next.iter().find_map(|(i, _)| {
            let mut more = most.clone();
            more.insert(*i, (most[i] * 2).min(goal[i]));
            (on_card(&more) <= may).then_some(more)
        });
        match fits {
            Some(m) => most = m,
            None => break,
        }
    }
    let mut o = vec![];
    for (i, n) in &need {
        let sizes = || of[*i].iter().filter_map(|f| files[f]);
        let got = most.get(i).copied().unwrap_or(USUAL);
        if sizes().any(|f| cut(f, got) != cut(f, USUAL)) {
            s.materials[*i].extras.insert(MOST.into(), got.into());
        }
        let long = |k: &(String, String)| files[k].map_or(0, |f| f[0].max(f[1]));
        let Some(src) = of[*i].iter().rev().max_by_key(|k| long(k)) else { continue };
        o.push(Fit { mat: s.materials[*i].name.clone(), src: src.0.clone(), file: long(src), want: n.want as f32, most: got.min(long(src)) });
    }
    o
}

/// Bytes of a measured mesh.
fn size(p: &[Part]) -> usize {
    p.iter().map(|p| std::mem::size_of_val(p.tris.as_slice()) + std::mem::size_of_val(p.groups.as_slice())).sum()
}

/// Hold every object with one of these materials against the cameras.
fn measure(s: &Scene, assets: &mut Assets, need: &mut BTreeMap<usize, Need>) {
    let by_id: HashMap<Id, usize> = s.materials.iter().enumerate().map(|(i, m)| (m.id, i)).collect();
    let objects: HashMap<Id, &Object> = s.objects.iter().map(|o| (o.id, o)).collect();
    let sources: HashMap<Id, &kiln_ir::Mesh> = s.meshes.iter().map(|m| (m.id, m)).collect();
    // an object and what it hangs on
    let up = |o: &Object, f: &dyn Fn(&Object) -> bool| {
        let mut at = objects.get(&o.id).copied();
        std::iter::from_fn(|| { let o = at?; at = o.parent.and_then(|p| objects.get(&p).copied()); Some(o) }).take(64).any(f)
    };
    // what particles copy flies about, and what falls or bends is somewhere else than here
    let copied: HashSet<Id> = s.objects.iter().filter_map(|o| o.phys.as_ref()?.particles.as_ref()).flat_map(|p| p.inst.iter().chain(&p.mat).copied()).collect();
    for (i, n) in need.iter_mut() {
        n.unknown |= copied.contains(&s.materials[*i].id);
    }
    let lost = |o: &Object, mi: &MeshInst| {
        mi.skin.is_some() || !mi.morph.is_empty() || o.armature.is_some() || !o.visible || copied.contains(&o.id)
            || up(o, &|o| o.phys.as_ref().is_some_and(|p| p.body.is_some() || p.cloth.is_some()) || !o.cons.is_empty() || !o.rig.is_empty() || o.parent_bone.is_some())
    };
    let mut src = Src::new(assets);
    src.assets.meshes.clear();
    let mut kept: usize = src.assets.measured.values().map(|p| size(p)).sum();
    let mut meshes: HashMap<Id, Arc<Vec<Part>>> = HashMap::new();
    let mut on_it: Vec<(&Object, Id, Vec<Option<usize>>)> = vec![];
    for o in &s.objects {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let Some(mesh) = sources.get(&mi.mesh) else { continue };
        // its own materials win over those of the mesh
        let slots = mesh.mats.len().max(o.mats.len());
        let mats: Vec<Option<usize>> = (0..slots).map(|k| by_id.get(o.mats.get(k).or(mesh.mats.get(k))?).copied().filter(|i| need.contains_key(i))).collect();
        if mats.iter().all(Option::is_none) {
            continue;
        }
        let known = !lost(o, mi) && meshes.entry(mi.mesh).or_insert_with(|| match &mesh.src {
            MeshSrc::Inline(d) => Arc::new(parts(d)),
            MeshSrc::Prim(p) => Arc::new(parts(&crate::prim::build(p))),
            MeshSrc::Ref(r) => {
                let key = format!("{}#{}", r.file, r.frag);
                if let Some(p) = src.assets.measured.get(&key) {
                    return p.clone();
                }
                let Ok(d) = crate::load::mesh_data(src.assets, r) else { return Arc::default() };
                let p = Arc::new(parts(&d));
                kept += size(&p);
                if kept <= KEPT {
                    src.assets.measured.insert(key.clone(), p.clone());
                }
                src.assets.meshes.insert(key, d);
                p
            }
        }).iter().any(|p| !p.tris.is_empty());
        if known {
            on_it.push((o, mi.mesh, mats));
        } else {
            mats.iter().flatten().for_each(|i| if let Some(n) = need.get_mut(i) { n.unknown = true });
        }
    }

    let views = views(&mut src, s);
    // what stands still needs a camera that stands still only once
    let mut apart: Vec<&View> = views.iter().collect();
    apart.dedup_by(|a, b| a.into == b.into && a.px == b.px && a.half == b.half);
    let all: Vec<&View> = views.iter().collect();
    let mut tracks: HashMap<Id, Vec<&Track>> = HashMap::new();
    for t in src.tracks(s) {
        tracks.entry(t.target).or_default().push(t);
    }
    let place = |o: &Object, frame: f32, moves: bool| {
        crate::geo::placed(o.id, frame, s.timeline.fps, |i| objects.get(&i).copied(), |i, each| if moves { tracks.get(&i).into_iter().flatten().for_each(|t| each(t)) })
    };
    let mut work = 0;
    for (o, mesh, mats) in on_it {
        let mut left: Vec<(usize, &Part)> = vec![];
        for (k, p) in meshes[&mesh].iter().enumerate() {
            if let Some(i) = mats.get(k).copied().flatten().filter(|i| need[i].want < need[i].top) {
                left.push((i, p));
            }
        }
        if left.is_empty() {
            continue;
        }
        if work > WORK {
            left.iter().for_each(|(i, _)| if let Some(n) = need.get_mut(i) { n.unknown = true });
            continue;
        }
        let moves = up(o, &|o| tracks.contains_key(&o.id));
        let rest = place(o, 0.0, false);
        let len = [0, 1, 2].map(|k| far([rest[0][k], rest[1][k], rest[2][k]]));
        let (thin, large) = (len[0].min(len[1]).min(len[2]), len[0].max(len[1]).max(len[2]));
        // metres that one picture covers
        let wide: Vec<f64> = left.iter().map(|(i, p)| {
            let area = if large - thin < 1e-3 * large {
                p.area * large * large
            } else {
                p.tris.iter().map(|t| area(&t.map(|q| mat4_point(&rest, q)))).sum()
            };
            (area / p.uv).sqrt() / need[i].k
        }).collect();
        for v in if moves { &all } else { &apart } {
            let m = mat4_mul(&v.into, &if moves { place(o, v.frame, true) } else { rest });
            for ((i, p), wide) in left.iter().zip(&wide) {
                let Some(n) = need.get_mut(i) else { continue };
                if !wide.is_finite() || *wide <= 0.0 {
                    n.unknown = true;
                    continue;
                }
                work += 1;
                let all = p.all.seen(&m, large);
                // what no camera has in its picture may be in a mirror: the usual size is enough for that
                for (seen, top) in [(true, n.top), (false, n.top.min(USUAL.into()))] {
                    if n.want >= top || v.dense(far(all.mid) - all.r) * wide <= n.want || seen && !v.sees(all.mid, all.r) {
                        continue;
                    }
                    // only what is nearer than this makes a difference; an orthographic camera sees all as large
                    let known = if v.px < 0.0 || n.want <= 0.0 { f64::MAX } else { v.px * wide / n.want };
                    let best = if v.px < 0.0 { 1.0 } else { nearest(p, &m, large, v, seen, known, &mut work) };
                    if best < known {
                        n.want = n.want.max((v.dense(best) * wide).min(top));
                    }
                }
            }
        }
    }
}

/// The cameras of the take.
fn views(src: &mut Src, s: &Scene) -> Vec<View> {
    let [w, h] = s.render.res.map(|x| f64::from(x) * f64::from(s.render.pct) / 100.0);
    let all = src.cameras(s).into_iter().filter_map(|(frame, m, c, lens)| {
        let px = f64::from(crate::geo::pixels(s, c, lens));
        let one = px.abs().max(1e-6);
        let around = c.pano.is_some() || c.ray.is_some() || c.proj == Proj::Ortho;
        let shift = c.shift.map(|x| f64::from(x.abs()) * w.max(h) / one);
        // with a little room around it: blur and a shaking hand look over the edge
        let half = if around { [0.0; 2] } else { [w / 2.0 / one * 1.05 + shift[0], h / 2.0 / one * 1.05 + shift[1]] };
        // the scale of a camera is no part of its view
        let l = [0, 1, 2].map(|k| far([m[0][k], m[1][k], m[2][k]]).max(1e-12));
        let m: Mat4 = [0, 1, 2, 3].map(|r| [0, 1, 2, 3].map(|k| if k < 3 { m[r][k] / l[k] } else { m[r][k] }));
        Some(View { frame, into: mat4_affine_inverse(&m)?, px, half })
    });
    all.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_as_large_as_it_is_seen() {
        let e = |f, want, least| enough([f, f], want, least);
        // one pixel of it for one of the screen, never more than the file has, never over the largest size
        assert_eq!([e(4096, 1500.0, 256), e(4096, 2300.0, 256), e(1024, 5000.0, 256), e(8192, 9000.0, 256)], [2048, 4096, 1024, 4096]);
        // below the usual size two, and no smaller than the least
        assert_eq!([e(4096, 512.0, 256), e(4096, 255.0, 256), e(4096, 1.0, 256), e(4096, 1.0, 1024)], [1024, 512, 256, 1024]);
        // a tenth too few is enough
        assert_eq!([e(4096, 1100.0, 256), e(4096, 1200.0, 256)], [1024, 2048]);
        // both sides count
        assert_eq!(enough([4096, 1024], 1000.0, 256), 2048);
        assert_eq!((cut([4096, 2048], 1024), cut([3000, 10], 1024)), ([1024, 512], [750, 2]));
    }

    #[test]
    fn only_what_is_in_the_picture_counts() {
        let v = View { frame: 0.0, into: kiln_ir::math::IDENTITY, px: 1000.0, half: [0.5, 0.3] };
        // ground one metre under a level camera: seen from 1 / 0.3 metres on
        let g = [[-50.0, -1.0, 50.0], [50.0, -1.0, 50.0], [0.0, -1.0, -500.0]];
        let is = |t: &Tri, seen: bool, d: f64| assert!((near(&v, t, seen) - d).abs() < 1e-9, "{t:?} {seen} {}", near(&v, t, seen));
        is(&g, true, (1.0f64 + 1.0 / 0.09).sqrt());
        is(&g, false, 1.0);
        // turned round it is the same; beside the picture or behind the camera there is nothing
        is(&[g[2], g[1], g[0]], false, 1.0);
        is(&g.map(|q| [q[0] + 400.0, q[1], q[2] / 5.0]), true, f64::MAX);
        is(&g.map(|q| [q[0], q[1], q[2] + 501.0]), true, f64::MAX);
        // a wall ahead, a corner of one, and one that is only a line
        let w = [[-1.0, -1.0, -4.0], [3.0, -1.0, -4.0], [-1.0, 3.0, -4.0]];
        is(&w, true, 4.0);
        is(&w.map(|q| [q[0] + 2.0, q[1], q[2]]), true, 17f64.sqrt());
        is(&[w[0], w[0], w[0]], false, 18f64.sqrt());
        assert!(!v.sees([0.0, 0.0, 5.0], 1.0) && v.sees([0.0, 0.0, -5.0], 0.1) && !v.sees([3.0, 0.0, -5.0], 0.1));
    }

    #[test]
    fn graphs_say_how_often_a_picture_repeats() {
        let of = |g: &str, repeat: f32| {
            let mut m = Material::new(Id(0), "");
            m.tex.push(Tex { slot: TexSlot::Base, src: kiln_ir::AssetRef::parse("a.png"), uv: 0, wrap: Default::default(), filter: Default::default(),
                xf: Some(kiln_ir::TexXf { offset: [0.3; 2], rotation: 0.4, scale: [repeat; 2] }) });
            m.graph = (!g.is_empty()).then(|| Box::new(kiln_mat::graph(g, &[]).expect(g)));
            repeats(&m).map(|x| (x * 100.0).round() / 100.0)
        };
        assert_eq!(of("", 3.0), Some(3.0));
        assert_eq!(of("base = image(base_tex, tex_uv*2).color", 3.0), Some(3.0), "the line has it once more");
        assert_eq!(of("base = image(base_tex, tex_uv*0.5).color", 3.0), Some(1.5));
        assert_eq!(of("base = image(base_tex, rotate(tex_uv - floor(tex_uv), angle=30) + 0.2).color", 3.0), Some(3.0));
        assert_eq!(of("base = image(base_tex, tex_uv + noise(pos, 4)*0.1).color", 3.0), None);
        assert_eq!(of("base = base*noise(pos, 4)", 3.0), Some(3.0), "it leaves the picture alone");
    }
}
