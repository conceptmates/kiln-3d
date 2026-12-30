//! One person as files: a GLB with the body, pictures of the skin, guide curves of the hair, and the lines of a scene.
use crate::age::{sag, years};
use crate::fit::{person, Tapes, Wish};
use crate::geo::*;
use crate::glb::Piece;
use crate::hair;
use crate::hands;
use crate::making::{rgb, Making};
use crate::model::Model;
use crate::rig::Rig;
use crate::shoes::{self, Foot, Shoe};
use crate::skin::{Look, Pictures, Sheet};
use crate::wear::{self, Cut};
use rayon::prelude::*;
use std::path::Path;

/// Everything about one person.
#[derive(Clone, Debug)]
pub struct Ask {
    pub wish: Wish,
    pub look: Look,
    pub eyes: String,
    pub hair: String,
    /// Clothes, each with its own colour or the usual one.
    pub top: (&'static Cut, Option<V>),
    pub pants: (&'static Cut, Option<V>),
    pub shoes: Option<(&'static Shoe, Option<V>)>,
    /// Movements of the face and how strong.
    pub face: Vec<(String, f32)>,
    pub detail: Detail,
    /// Bones for the fingers.
    pub fingers: bool,
    /// The clothes are simulated: they swing and fold as the person moves.
    pub moving: bool,
}

/// How near the person is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detail {
    /// Points along a side of the pictures of the skin.
    pub size: usize,
    /// Share of the hairs.
    pub hairs: f32,
}

impl Detail {
    pub const NEAR: Detail = Detail { size: 4096, hairs: 1.0 };
    pub const MID: Detail = Detail { size: 2048, hairs: 0.6 };
    pub const FAR: Detail = Detail { size: 1024, hairs: 0.2 };
}

/// The body of one person, standing at ease.
pub struct Body {
    pub v: Vec<V>,
    pub j: Vec<V>,
    /// The same before the arms came down and the feet stood on the ground, and what brought it there.
    pub v0: Vec<V>,
    pub j0: Vec<V>,
    pub turns: Vec<(usize, V, f32)>,
    pub drop: f32,
    pub n: Vec<V>,
    pub f: Vec<[u32; 3]>,
    /// The middle of the eyeballs and how large they are, left and right.
    pub eyes: [(V, f32); 2],
}

/// Points of the picture and the faces between them: a point of the body where the picture has a seam comes twice.
pub struct Flat {
    pub from: Vec<u32>,
    pub uv: Vec<[f32; 2]>,
    pub f: Vec<[u32; 3]>,
}

pub fn flat(m: &Model, mut keep: impl FnMut(&[u32; 4]) -> bool) -> Flat {
    let mut at = std::collections::HashMap::new();
    let mut o = Flat { from: vec![], uv: vec![], f: vec![] };
    for (q, t) in m.quads.iter().zip(m.uvs.as_chunks::<4>().0) {
        if !keep(q) {
            continue;
        }
        let k: [u32; 4] = std::array::from_fn(|k| {
            *at.entry((q[k], (t[k][0] * 65536.0).round() as i32, (t[k][1] * 65536.0).round() as i32)).or_insert_with(|| {
                o.from.push(q[k]);
                o.uv.push(t[k]);
                o.from.len() as u32 - 1
            })
        });
        o.f.extend([[k[0], k[1], k[2]], [k[0], k[2], k[3]]]);
    }
    o
}

/// The ball nearest to some points.
fn ball(p: &[V]) -> (V, f32) {
    // |p|^2 = 2 p.c + (r^2 - |c|^2): four numbers, least squares
    let mid = mul(p.iter().fold([0.0; 3], |a, b| add(a, *b)), 1.0 / p.len() as f32);
    let mut a = [[0.0f64; 5]; 4];
    for q in p {
        let q = sub(*q, mid).map(f64::from);
        let row = [2.0 * q[0], 2.0 * q[1], 2.0 * q[2], 1.0, q[0] * q[0] + q[1] * q[1] + q[2] * q[2]];
        for r in 0..4 {
            (0..5).for_each(|c| a[r][c] += row[r] * row[c]);
        }
    }
    for c in 0..4 {
        let d = a[c][c];
        let from = a[c];
        for r in (0..4).filter(|r| *r != c) {
            let f = a[r][c] / d;
            a[r].iter_mut().zip(&from).skip(c).for_each(|(x, y)| *x -= f * y);
        }
    }
    let x: [f64; 4] = std::array::from_fn(|k| a[k][4] / a[k][k]);
    let r = (x[3] + x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).max(0.0).sqrt();
    (add(mid, [x[0] as f32, x[1] as f32, x[2] as f32]), r as f32)
}

/// The feet below the hips: the model stands with its legs apart, a person at ease does not.
fn stance(m: &Model) -> Vec<(usize, V, f32)> {
    const IN: f32 = 3.6;
    [("left", 1.0f32), ("right", -1.0)].iter().flat_map(|(side, s)| [("leg", IN), ("foot", -IN)].map(|(j, deg)| (m.joint(&format!("{side}_{j}")), [0.0, *s, 0.0], deg))).collect()
}

/// How a person stands at ease: joint, axis, degrees.
fn at_ease(m: &Model) -> Vec<(usize, V, f32)> {
    let mut t = vec![];
    for (side, s) in [("left", 1.0f32), ("right", -1.0)] {
        let j = |n: &str| m.joint(&format!("{side}_{n}"));
        // arms down from the side, the elbow a little bent to the front
        t.push((j("shoulder"), [0.0, s, 0.0], 4.0));
        t.push((j("arm"), [0.0, s, 0.0], 35.0));
        t.push((j("arm"), [1.0, 0.0, 0.0], 4.0));
        let (elbow, hand) = (m.joints[j("elbow")], m.joints[j("hand")]);
        let fore = unit(sub(hand, elbow));
        // the axis that bends the elbow to the front: across the arm and the front
        t.push((j("elbow"), unit(cross(fore, [0.0, -1.0, 0.0])), 14.0));
        // the thumbs to the front
        t.push((j("elbow"), fore, 5.0 * s));
        t.push((j("hand"), fore, 8.0 * s));
        hands::at_ease(m, side, &mut t);
    }
    t
}

/// The face of someone who thinks of nothing: never quite even, and not the same on any two.
fn at_rest(man: bool, age: f32, seed: u32) -> Vec<(String, f32)> {
    let r = |k: u32| rnd(seed, k, 210);
    let smile = if man { 0.07 + 0.14 * r(1) } else { 0.13 + 0.17 * r(1) };
    let mut f = vec![];
    let mut both = |n: &str, k: f32, odd: f32| {
        f.push((format!("{n}_l"), k * (1.0 + odd)));
        f.push((format!("{n}_r"), k * (1.0 - odd)));
    };
    both("lip_corner_puller", smile, 0.5 * (r(2) - 0.5));
    both("dimpler", 0.10 * r(3), 0.0);
    both("cheek_raiser", 0.35 * smile, 0.0);
    both("lid_tightener", 0.08 * r(4), 0.3 * (r(5) - 0.5));
    both("upper_lid_raiser", 0.26 + 0.16 * r(8), 0.2 * (r(9) - 0.5));
    if man {
        both("brow_lowerer", 0.08 + 0.16 * r(6), 0.4 * (r(7) - 0.5));
    } else {
        both("outer_brow_raiser", 0.10 * r(6), 0.5 * (r(7) - 0.5));
    }
    // the model's lips are fuller than most; those of men are thinner, and all grow thinner with the years
    let thin = if man { 0.22 } else { 0.16 } + 0.16 * r(10) + 0.10 * years(age);
    f.extend(["lb", "lt", "rb", "rt"].map(|n| (format!("lip_suck_{n}"), thin)));
    f
}

/// A narrow jaw would let gums and teeth through the skin: all that lies in the mouth grows smaller together until it fits.
fn tuck(m: &Model, v: &mut [V]) {
    let (skin, other, hard) = (m.bits(&["skin"]), m.bits(&["mouth_sock", "eye_sockets", "upper_lip", "lower_lip"]), m.bits(&["teeth", "gums", "tongue"]));
    let f = m.tris();
    let near_mouth = |i: &u32| (1.44..1.60).contains(&m.rest[*i as usize][2]);
    let (from, faces) = part(&f, v.len(), |t| t.iter().all(|i| m.groups[*i as usize] & skin != 0 && near_mouth(i)) && !t.iter().any(|i| m.groups[*i as usize] & other != 0));
    let s = Surface::new(from.iter().map(|i| v[*i as usize]).collect(), faces, 0.006);
    let inside: Vec<usize> = (0..v.len()).filter(|i| m.groups[*i] & hard != 0).collect();
    let back = inside.iter().fold(f32::MIN, |a, i| a.max(v[*i][1]));
    for _ in 0..12 {
        if !inside.par_iter().any(|i| s.near(v[*i], 0.012).is_some_and(|h| h.d > -0.002)) {
            break;
        }
        inside.iter().for_each(|i| (v[*i][0], v[*i][1]) = (v[*i][0] * 0.98, back + (v[*i][1] - back) * 0.98));
    }
}

impl Body {
    pub fn new(m: &Model, ask: &Ask, z: &[f32]) -> Body {
        let (mut v, mut j) = m.figure(z);
        // fuller faces hide the hollows
        let thick = ask.wish.weight / (ask.wish.height * ask.wish.height);
        sag(m, &mut v, ask.look.age, smooth(27.0, 21.0, thick));
        for (n, k) in at_rest(ask.wish.man, ask.look.age, ask.wish.seed).into_iter().filter(|(n, _)| !ask.face.iter().any(|f| f.0 == *n)).chain(ask.face.iter().cloned()) {
            m.pull(&mut v, &n, k);
        }
        tuck(m, &mut v);
        // clothes are cut on legs that stand as they will
        m.pose(&mut v, &mut j, &stance(m));
        let (v0, j0, turns) = (v.clone(), j.clone(), at_ease(m));
        m.pose(&mut v, &mut j, &turns);
        let drop = v.iter().fold(f32::MAX, |a, p| a.min(p[2])) - ask.shoes.map_or(0.0, |s| s.0.sole);
        v.iter_mut().chain(&mut j).for_each(|p| p[2] -= drop);
        let f = m.tris();
        let n = normals(&v, &f);
        let white = m.bits(&["scleras"]);
        let eye = |g: &str| {
            let b = m.bits(&[g]);
            ball(&(0..v.len()).filter(|i| m.groups[*i] & b != 0 && m.groups[*i] & white != 0).map(|i| v[i]).collect::<Vec<_>>())
        };
        let eyes = [eye("left_eye"), eye("right_eye")];
        Body { v, j, v0, j0, turns, drop, n, f, eyes }
    }

    /// A part of the body as a mesh of its own.
    pub fn piece(&self, m: &Model, keep: impl FnMut(&[u32; 4]) -> bool) -> Piece {
        self.piece_at(m, &self.v, keep)
    }

    /// The same with the points of the body at `v`.
    fn piece_at(&self, m: &Model, v: &[V], keep: impl FnMut(&[u32; 4]) -> bool) -> Piece {
        let p = flat(m, keep);
        let of = |v: &[V]| p.from.iter().map(|i| v[*i as usize]).collect::<Vec<V>>();
        Piece { v: of(v), n: of(&self.n), uv: p.uv, f: p.f, bind: p.from.iter().map(|i| m.bind[*i as usize]).collect(), ..Piece::default() }
    }
}

impl Pictures {
    /// Colour, roughness and relief as JPEG.
    fn files(&self) -> Result<[Vec<u8>; 3], String> {
        let jpg = |px: &[u8], good: u8| {
            let mut out = vec![];
            let mut e = jpeg_encoder::Encoder::new(&mut out, good);
            e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
            e.encode(px, self.size as u16, self.size as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
            Ok::<_, String>(out)
        };
        let mr: Vec<u8> = self.rough.iter().flat_map(|r| [0, *r, 0]).collect();
        let (a, (b, c)) = rayon::join(|| jpg(self.colour.as_flattened(), 93), || rayon::join(|| jpg(&mr, 85), || jpg(self.normal.as_flattened(), 94)));
        Ok([a?, b?, c?])
    }
}

/// Half as wide as an iris is, which is nearly the same on all grown people; the balls of the model are larger than real ones.
const IRIS: f32 = 0.00585;

/// Goes up when the same words make another person than before.
const VERSION: u32 = 2;

/// The name of the files of a person: all that changes them is in it. Colours of clothes and eyes stand in the lines alone.
fn stem(a: &Ask) -> String {
    let all = format!("{VERSION} {:?} {:?} {} {} {} {:?} {:?} {:?} {}", a.wish, a.look, a.hair, a.top.0.name, a.pants.0.name, a.shoes.map(|s| s.0.name), a.face, a.detail, a.fingers);
    format!("person-{:016x}", all.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)))
}

/// The lines of the scene for one person, `%` standing for the name: bones, materials, meshes, objects, hair. The files they name
/// are made in `dir`, which the scene calls `at` (empty, or with a slash at its end), unless they lie there from before; only
/// then `model` is asked for.
pub fn lines(ask: &Ask, dir: &Path, at: &str, model: impl FnOnce() -> Result<Model, String>) -> Result<String, String> {
    let stem = stem(ask);
    let kept = dir.join(format!("{stem}.lines"));
    let there = |t: &String| t.split('"').skip(1).step_by(2).all(|f| dir.join(f.split('#').next().unwrap_or(f)).exists());
    let text = match std::fs::read_to_string(&kept).ok().filter(there) {
        Some(t) => t,
        None => {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let t = make(&model()?, ask, dir, &stem)?;
            std::fs::write(&kept, &t).map_err(|e| format!("{}: {e}", kept.display()))?;
            t
        }
    };
    // files stand in the kept lines without a folder
    let mut out = text.split('"').enumerate().map(|(i, t)| if i % 2 == 1 { format!("\"{at}{t}\"") } else { t.to_string() }).collect::<String>();
    let cloth = |c: (&Cut, Option<V>)| c.1.unwrap_or(c.0.cloth.0);
    // jeans are sewn with yellow thread, all else with its own colour
    let thread = |c: (&Cut, Option<V>)| if c.0.cloth.3 == "denim" { [0.42, 0.21, 0.06] } else { mul(cloth(c), 0.8) };
    let leather = ask.shoes.map_or([0.0; 3], |s| s.1.unwrap_or(s.0.colours[0]));
    for (k, v) in [("{top}", cloth(ask.top)), ("{top thread}", thread(ask.top)), ("{pants}", ask.pants.0.bare(cloth(ask.pants))), ("{pants thread}", thread(ask.pants)), ("{shoes}", leather)] {
        out = out.replace(k, &rgb(v)).replace(&k.replace('}', " fuzz}"), &rgb(crate::making::fuzz(v)));
    }
    if ask.moving {
        for (name, cut) in [("Top", ask.top.0), ("Pants", ask.pants.0)] {
            out += &format!("cloth %_{name} {}\n", cut.moves());
        }
    }
    Ok(out.replace("{eyes}", &ask.eyes))
}

fn make(m: &Model, ask: &Ask, dir: &Path, stem: &str) -> Result<String, String> {
    let t = std::time::Instant::now();
    let step = |w: &str| if std::env::var_os("KILN_TIMES").is_some() { eprintln!("{w} {:.2} s", t.elapsed().as_secs_f32()) };
    let z = person(m, &Tapes::new(m), &ask.wish);
    let body = Body::new(m, ask, &z);
    step("body");
    let rig = Rig::new(m, &body, ask.fingers);
    let mut mk = Making::new(&rig, dir, stem);
    // the skin is painted while the clothes are hung
    let (pictures, clothes) = rayon::join(
        || Sheet::new(m, ask.detail.size).paint(m, &ask.look).files(),
        || Clothes::hang(m, &body, ask),
    );
    step("skin and clothes");
    let [colour, rough, relief] = pictures?;
    let [colour, rough, relief] = [mk.save("_col.jpg", &colour)?, mk.save("_mr.jpg", &rough)?, mk.save("_nrm.jpg", &relief)?];
    mk.mat("%_Skin", [1.0; 3], 1.0, &format!("metal=0 base_tex=\"{colour}\" mr_tex=\"{rough}\" normal_tex=\"{relief}\" subsurface=0.5 specular=0.5"));
    let (skin, inner) = (m.bits(&["skin"]), m.bits(&["mouth_sock", "eye_sockets"]));
    let all = |q: &[u32; 4], b: u64| q.iter().all(|i| m.groups[*i as usize] & b != 0);
    mk.object("Skin", vec![(body.piece_at(m, &clothes.skin, |q| all(q, skin) && !all(q, inner) && !q.iter().all(|i| clothes.hidden[*i as usize])), "%_Skin")]);
    let mut mouth = vec![(body.piece(m, |q| all(q, skin) && all(q, inner)), "person_mouth")];
    mk.mat("person_mouth", [0.42, 0.10, 0.09], 0.25, "");
    for (group, mat, colour, rough) in [("teeth", "person_teeth", [0.76, 0.70, 0.58], 0.2), ("gums", "person_gums", [0.55, 0.19, 0.17], 0.3), ("tongue", "person_tongue", [0.50, 0.17, 0.15], 0.35)] {
        let b = m.bits(&[group]);
        mk.mat(mat, colour, rough, "");
        mouth.push((body.piece(m, |q| all(q, b)), mat));
    }
    mk.object("Mouth", mouth);
    let fine = if ask.detail == Detail::NEAR { " detail=near" } else { "" };
    for ((side, bone), (c, r)) in [("EyeL", "eye_L"), ("EyeR", "eye_R")].iter().zip(body.eyes) {
        // it hangs on its bone, which stands upright from its middle
        mk.lines += &format!("add part=eye name=%_{side} look={{eyes}} lids=false{fine} iris={:.3} r={r:.5} pos={:.5},{:.5},{:.5}\nobj %_{side} parent=% bone={bone} pos=0,-0.02,0 rot=-90,0,0\n", IRIS / r, c[0], c[1], c[2]);
    }
    hair::grow(m, &body, &clothes.over(&body), ask, &mut mk)?;
    step("hair");
    clothes.write(ask, &mut mk)?;
    let out = mk.finish();
    step("written");
    out
}

/// What a person wears, as it hangs on them.
struct Clothes {
    top: wear::Garment,
    pants: wear::Garment,
    socks: wear::Mesh,
    /// The parts of both shoes, left and right.
    shoes: [Vec<shoes::Part>; 2],
    /// Points of the body that cannot be seen.
    hidden: Vec<bool>,
    /// The body as it lies under the clothes.
    skin: Vec<V>,
    /// What moving clothes lie on: all of the skin, and in shoes their leather.
    floor: Piece,
}

impl Clothes {
    /// What long hair falls over.
    fn over(&self, b: &Body) -> hair::Over {
        let (cloth, band) = (&self.top.cloth, &self.top.band);
        let n = cloth.v.len() as u32;
        let f = cloth.f.iter().copied().chain(band.f.iter().map(|t| t.map(|i| i + n))).collect();
        let cloth = Surface::new([&cloth.v[..], &band.v].concat(), f, 0.012);
        let out = |(v, under): (&V, &bool)| if *under { cloth.near(*v, 0.08).map_or(*v, |h| on(h.p, h.n, 0.001)) } else { *v };
        hair::Over { v: b.v.par_iter().zip(&self.top.hidden).map(out).collect(), cloth: Some(cloth) }
    }

    fn hang(m: &Model, body: &Body, ask: &Ask) -> Clothes {
        let mut under = wear::Under::default();
        let mut hidden = vec![false; body.v.len()];
        let (mut on_feet, mut blocks, mut socks) = ([vec![], vec![]], vec![], wear::Mesh::default());
        if let Some((s, colour)) = ask.shoes {
            let feet = ["left", "right"].map(|side| Foot::new(m, &body.v0, &body.f, side));
            hidden = body.v0.iter().map(|p| feet.iter().any(|f| f.hides(s, *p))).collect();
            under.hidden.clone_from(&hidden);
            on_feet = feet.each_ref().map(|foot| {
                let (parts, block) = shoes::make(s, foot, colour, ask.pants.0.hem > 0.2);
                blocks.push(block);
                parts
            });
            // trousers lie on the leather and on the tongue
            under.shoes = Some(on_feet.each_ref().map(|parts| {
                let (mut v, mut f) = (vec![], vec![]);
                for p in parts.iter().filter(|p| ["Upper", "Tongue"].contains(&p.name)) {
                    let n = v.len() as u32;
                    v.extend(&p.mesh.v);
                    f.extend(p.mesh.f.iter().map(|t| t.map(|i| i + n)));
                }
                Surface::new(v, f, 0.01)
            }));
            on_feet.iter_mut().flatten().map(|p| &mut p.mesh).chain(&mut blocks).for_each(|m| m.v.iter_mut().for_each(|v| v[2] -= body.drop));
            socks = wear::socks(m, body, s.socks.1);
        }
        let mut pants = wear::make(m, body, ask.pants.0, &under);
        // a shirt hangs over the trousers as they are
        let v = pants.cloth.v.iter().map(|v| [v[0], v[1], v[2] + body.drop]).collect();
        under.trousers = Some((Surface::new(v, pants.cloth.f.clone(), 0.02), pants.cloth.bind.clone()));
        let top = wear::make(m, body, ask.top.0, &under);
        for h in [&pants.hidden, &top.hidden] {
            hidden.iter_mut().zip(h).for_each(|(a, b)| *a |= b);
        }
        pants.tuck(&top);
        let mut skin = body.v.clone();
        pants.pressed.iter().chain(&top.pressed).for_each(|(i, p)| skin[*i] = *p);
        let (outer, inner) = (m.bits(&["skin"]), m.bits(&["mouth_sock", "eye_sockets"]));
        let all = |q: &[u32; 4], b: u64| q.iter().all(|i| m.groups[*i as usize] & b != 0);
        let in_shoe = |i: &u32| under.hidden.get(*i as usize).is_some_and(|h| *h);
        let mut floor = Piece { n: vec![], uv: vec![], ..body.piece(m, |q| all(q, outer) && !all(q, inner) && !q.iter().all(in_shoe)) };
        for b in blocks {
            floor.join(Piece { v: b.v, f: b.f, bind: b.bind, ..Piece::default() });
        }
        Clothes { top, pants, socks, shoes: on_feet, hidden, skin, floor }
    }

    fn write(self, ask: &Ask, mk: &mut Making) -> Result<(), String> {
        let piece = |p: wear::Mesh| Piece { v: p.v, n: p.n, uv: p.uv, f: p.f, bind: p.bind, colour: p.colour };
        for (name, key, (cut, _), w) in [("Top", "top", ask.top, self.top), ("Pants", "pants", ask.pants, self.pants)] {
            let (colour, rough, sheen, weave) = cut.cloth;
            let mats = [format!("%_{name}"), format!("%_{name}Band"), format!("%_{name}Thread")];
            let mut list = vec![];
            for (p, mat, says, weave) in [(w.cloth, &mats[0], key.to_string(), weave), (w.band, &mats[1], key.to_string(), "rib"), (w.thread, &mats[2], format!("{key} thread"), "rib")] {
                if !p.f.is_empty() {
                    let own = if p.colour.is_empty() { "" } else { " vcol=true" };
                    mk.cloth(mat, colour, &format!("{{{says}}}"), rough, sheen, &format!("0.25{own}"), weave)?;
                    list.push((piece(p), mat.as_str()));
                }
            }
            mk.object(name, list);
            mk.aside(&format!("{name}_sim"), piece(w.sim), &w.cut);
        }
        mk.aside("Body_sim", self.floor, &[]);
        let Some((s, _)) = ask.shoes else { return Ok(()) };
        mk.cloth("%_Socks", s.socks.0, &rgb(s.socks.0), 0.95, 0.1, "0.2", "rib")?;
        mk.object("Socks", vec![(piece(self.socks), "%_Socks")]);
        let [left, right] = self.shoes;
        let mut list = vec![];
        let names: Vec<String> = left.iter().map(|p| if p.name == "Upper" { "%_Shoes".into() } else { format!("%_{}", p.name) }).collect();
        for ((l, r), mat) in left.into_iter().zip(right).zip(&names) {
            let says = if ["Upper", "Tongue"].contains(&l.name) { "{shoes}".into() } else { rgb(l.colour) };
            mk.cloth(mat, l.colour, &says, l.rough, 0.0, "0.5", l.weave)?;
            let mut both = piece(l.mesh);
            both.join(piece(r.mesh));
            list.push((both, mat.as_str()));
        }
        mk.object("Shoes", list);
        Ok(())
    }
}

/// The model and someone of these words, for the tests that need a body.
#[cfg(test)]
pub fn someone(name: &str, words: &str) -> Option<(Model, Ask, Body)> {
    let m = crate::get::for_test()?;
    let kv: Vec<_> = words.split(' ').filter_map(|w| w.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let a = crate::words::ask(name, &kv).unwrap();
    let b = Body::new(&m, &a, &person(&m, &Tapes::new(&m), &a.wish));
    Some((m, a, b))
}

/// The body with its top on, for the tests that need clothes.
#[cfg(test)]
pub fn worn(m: &Model, b: &Body, ask: &Ask) -> hair::Over {
    Clothes::hang(m, b, ask).over(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slim or heavy: next to no cloth lies under skin that is drawn, and trousers are not much wider than the hips in them.
    #[test]
    fn clothes_lie_on_the_body() {
        for words in ["body=woman height=1.67 weight=55 top=tee pants=jeans", "body=man height=1.80 weight=98 top=sweater pants=chinos shoes=shoes"] {
            let Some((m, a, b)) = someone("Mia", words) else { return };
            let c = Clothes::hang(&m, &b, &a);
            let skin = Surface::new(c.skin.clone(), b.f.clone(), 0.012);
            for (name, g) in [("top", &c.top), ("pants", &c.pants)] {
                let seen = |t: u32| !b.f[t as usize].iter().all(|i| c.hidden[*i as usize]);
                let deep: Vec<f32> = g.cloth.v.par_iter().filter_map(|p| skin.near(*p, 0.02).filter(|h| seen(h.tri))).map(|h| h.d).filter(|d| *d < -0.001).collect();
                let most = deep.iter().fold(0.0f32, |a, d| a.min(*d));
                eprintln!("{words}: {name}: {} of {} points under the skin, {:.1} mm deep", deep.len(), g.cloth.v.len(), -1000.0 * most);
                assert!(deep.len() * 200 < g.cloth.v.len(), "{words}: {name}: {} of {} points under the skin", deep.len(), g.cloth.v.len());
            }
            let hip = |v: &V| (v[2] / a.wish.height - 0.505).abs() < 0.012;
            let wide = |p: &mut dyn Iterator<Item = V>| p.filter(hip).fold(0.0f32, |a, p| a.max(p[0].abs()));
            let legs = (0..b.v.len()).filter(|i| m.rest[*i][0].abs() < 0.25).map(|i| b.v[i]);
            let (body, cloth) = (wide(&mut { legs }), wide(&mut c.pants.cloth.v.iter().copied()));
            eprintln!("{words}: hips {body:.3} m, trousers {cloth:.3} m to a side");
            assert!((1.0..1.15).contains(&(cloth / body)), "{words}: hips {body} m, trousers {cloth} m to a side");
        }
    }

    /// Everybody stands on the ground, and as tall as asked.
    #[test]
    fn people_stand_on_the_ground() {
        for (words, tall) in [("body=woman height=1.55 shoes=none", 1.55), ("body=man height=1.95 shoes=none", 1.95)] {
            let Some((_, _, b)) = someone("Lea", words) else { return };
            let (low, high) = b.v.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p[2]), a.1.max(p[2])));
            assert!(low.abs() < 1e-4 && (high - tall).abs() < 0.02, "{words}: from {low} to {high} m");
        }
    }
}
