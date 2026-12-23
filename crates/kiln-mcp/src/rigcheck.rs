//! Rig checks agents need, each `!` line with an applyable fix ([`crate::review::fix`]):
//!
//! - a limb through the body: limb bone chains sampled against the body, one box per torso bone
//!   (the rest vertices it mostly weights, in that bone's frame, so the box bends with it);
//!   fix: a key rotating the limb's root bone about its head until the chain is out;
//! - feet sliding: a foot bone whose lowest end is down (within 1.5 cm of its lowest over the
//!   timeline, rising or sinking under 6 mm a frame) and moving sideways; fix: the armature's travel re-keyed at the speed the planted
//!   feet ask for, when it is a straight line;
//! - the foot that carries sliding on a walk: at every step the stillest end (heel or toe) of the feet near the lowest;
//! - `ik` on a leg that is straight at rest, which it cannot bend;
//! - an Euler key flipping across ±180: Blender interpolates the long way round; fix: the keys
//!   unwrapped, so each turn takes the short way.
use crate::review::fix;
use crate::riglower::{self, Posed, RigCache};
use kiln_ir::math::{self, Mat4};
use kiln_ir::{Id, Object, Prop, Scene};
use kiln_oracle::Anim;
use kiln_rig::bmath::{self as bm, M4, V3};
use kiln_rig::rig::{ConKind, Target};
use kiln_rig::Rot;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

const TORSO: [&str; 9] = [
    "spine", "chest", "torso", "pelvis", "hip", "abdomen", "waist", "belly", "body",
];
const NOT_LIMB: [&str; 4] = ["root", "neck", "head", "jaw"];
const FEET: [&str; 3] = ["foot", "toe", "ankle"];

fn named(n: &str, l: &[&str]) -> bool {
    let n = n.to_lowercase();
    l.iter().any(|w| n.contains(w))
}

fn num(x: f32) -> String {
    crate::text::short((x as f64 * 100.0).round() / 100.0)
}

fn cm(x: f32) -> String {
    format!("{} cm", (x * 100.0).round())
}

fn deg3(e: [f64; 3]) -> String {
    e.iter()
        .map(|x| num(x.to_degrees() as f32))
        .collect::<Vec<_>>()
        .join(",")
}

/// One frame: object worlds and posed armatures.
pub struct Frame {
    pub f: i32,
    pub worlds: HashMap<Id, Mat4>,
    pub posed: HashMap<Id, Posed>,
}

/// Every frame of the timeline posed.
pub fn frames(s: &Scene, anim: &Anim) -> Vec<Frame> {
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    (a..=b)
        .map(|f| {
            let worlds = anim.pose(s, f as f32);
            let (posed, _) = riglower::pose_all(s, &worlds, f as f32);
            Frame { f, worlds, posed }
        })
        .collect()
}

/// The rig checks of `s` (`\n`-led; empty without rig lines). `cache`: rest meshes.
///
/// ```
/// let src = "kiln 1\nscene s\ntimeline frames=0..10\nobj Rig\nbone Rig.a head=0,0,0 tail=0,0,1\n\
///     pose Rig.a frame=0 rot=0,0,170\npose Rig.a frame=10 rot=0,0,-170\n";
/// let s = kiln_lang::parse(src).unwrap();
/// let t = kiln_mcp::rigcheck::lines(&s, &kiln_oracle::Anim::default(), std::path::Path::new("."), &mut Default::default());
/// assert!(t.contains("! Rig.a rot z flips 170° → -170° between keys f0 and f10"), "{t}");
/// assert!(t.contains("⟨fix pose Rig.a frame=10 rot=0,0,190⟩"), "{t}");
/// ```
pub fn lines(s: &Scene, anim: &Anim, dir: &Path, cache: &mut RigCache) -> String {
    if !s.objects.iter().any(|o| !o.rig.is_empty()) {
        return String::new();
    }
    let (s, told) = walked(s, dir);
    let s = &*s;
    let fr = frames(s, anim);
    let mut out: String = told.iter().map(|t| format!("\n{t}")).collect();
    for arm in s.objects.iter().filter(|o| !o.rig.is_empty()) {
        if fr.first().is_none_or(|f| !f.posed.contains_key(&arm.id)) {
            continue;
        }
        let mut ok = vec![];
        let t = flips(arm);
        if t.is_empty() {
            ok.push("no Euler flips");
        }
        out += &t;
        match limbs(s, dir, cache, arm, &fr) {
            Some(t) if t.is_empty() => ok.push("limbs clear of the body"),
            Some(t) => out += &t,
            None => {}
        }
        match feet(anim, arm, &fr) {
            Some(t) if t.is_empty() => match carrying(s, arm, &fr) {
                Some(t) => out += &t,
                None => ok.push("planted feet stay put"),
            },
            Some(t) => out += &t,
            None => {}
        }
        out += &missed(s, arm, &fr);
        if !ok.is_empty() {
            let _ = write!(
                out,
                "\nrig {} f{}..{}: {}",
                arm.name,
                s.timeline.start,
                s.timeline.end,
                ok.join(", ")
            );
        }
    }
    out
}

/// `s` with the bone keys of the figures that walk and of what swings on them, and what they do on their way.
pub fn walked<'a>(s: &'a Scene, dir: &Path) -> (Cow<'a, Scene>, Vec<String>) {
    if !s.objects.iter().any(|o| o.moves.iter().any(|m| m.kind.legs() || m.kind == kiln_ir::moves::MoveKind::Flap || m.bone.is_some())) {
        return (Cow::Borrowed(s), vec![]);
    }
    kiln_io::code::walked(s, &mut kiln_io::glb::Assets::new(dir))
}

/// Euler keys crossing ±180 between neighbours: the keys from there on, unwrapped.
fn flips(arm: &Object) -> String {
    let mut out = String::new();
    let mut ks: Vec<_> = riglower::keys(&arm.rig).into_iter().collect();
    ks.sort_by(|a, b| a.0.cmp(&b.0));
    for (bone, k) in ks {
        let eul: Vec<(f32, [f32; 3])> = k
            .iter()
            .filter_map(|k| match k.rot {
                Some(Rot::Euler(e, _)) => Some((k.frame, e.map(f32::to_degrees))),
                _ => None,
            })
            .collect();
        if eul.len() < 2 {
            continue;
        }
        let (mut raw, mut unw) = (eul[0].1, eul[0].1);
        let mut first: Option<String> = None;
        let mut fixes = vec![];
        for w in eul.windows(2) {
            let (f0, f1, e) = (w[0].0, w[1].0, w[1].1);
            let mut u = e;
            for c in 0..3 {
                let d = e[c] - raw[c];
                if first.is_none()
                    && d.abs() > 180.0
                    && e[c].abs() <= 180.5
                    && raw[c].abs() <= 180.5
                {
                    first = Some(format!(
                        "\n! {}.{bone} rot {} flips {}° → {}° between keys f{} and f{}: Blender turns it {}° the long way round",
                        arm.name,
                        ["x", "y", "z"][c],
                        num(raw[c]),
                        num(e[c]),
                        num(f0),
                        num(f1),
                        num(d.abs())
                    ));
                }
                u[c] = e[c] + 360.0 * ((unw[c] - e[c]) / 360.0).round();
            }
            if u.iter().zip(&e).any(|(a, b)| (a - b).abs() > 1e-3) {
                fixes.push(format!(
                    "pose {}.{bone} frame={} rot={}",
                    arm.name,
                    num(f1),
                    u.iter().map(|x| num(*x)).collect::<Vec<_>>().join(",")
                ));
            }
            raw = e;
            unw = u;
        }
        if let Some(l) = first {
            out += &l;
            const CAP: usize = 12;
            if fixes.len() > CAP {
                let _ = write!(
                    out,
                    " ({} keys; the first {CAP} here, inspect again for the rest)",
                    fixes.len()
                );
            }
            for f in fixes.iter().take(CAP) {
                out += &fix(f);
            }
        }
    }
    out
}

/// Per torso bone: its rest box (bone frame) around the rest vertices it weights 0.25 or more,
/// stretched along the whole bone.
fn torso_boxes(
    s: &Scene,
    dir: &Path,
    cache: &mut RigCache,
    arm: &Object,
    p: &Posed,
) -> Vec<Option<(V3, V3)>> {
    let bones = &p.rig.arm.bones;
    let mut boxes: Vec<Option<(V3, V3)>> = vec![None; bones.len()];
    let rest_w = s.world_matrices();
    let arm_inv = bm::inv4(&riglower::to_rig(
        rest_w.get(&arm.id).unwrap_or(&math::IDENTITY),
    ));
    let inv: Vec<M4> = bones.iter().map(|b| bm::inv4(&b.arm_mat)).collect();
    let torso: Vec<bool> = bones
        .iter()
        .map(|b| named(&b.def.name, &TORSO) && !named(&b.def.name, &NOT_LIMB))
        .collect();
    for o in s.objects.iter().filter(|o| o.armature == Some(arm.id)) {
        let ow = rest_w.get(&o.id).copied().unwrap_or(math::IDENTITY);
        let Some((d, names)) = cache.mesh(s, dir, o, &ow) else {
            continue;
        };
        let t2a = bm::mul4(&arm_inv, &riglower::to_rig(&ow));
        let map: Vec<Option<usize>> = names.iter().map(|n| p.rig.arm.find(n)).collect();
        for pr in &d.prims {
            for ((v, j), w) in pr.positions.iter().zip(&pr.joints).zip(&pr.weights) {
                for k in 0..4 {
                    let Some(Some(bi)) = map.get(j[k] as usize) else {
                        continue;
                    };
                    if !torso[*bi] || w[k] < 0.25 {
                        continue;
                    }
                    let q = bm::xform(&inv[*bi], bm::xform(&t2a, *v));
                    let b = boxes[*bi].get_or_insert((q, q));
                    for (c, qc) in q.iter().enumerate() {
                        b.0[c] = b.0[c].min(*qc);
                        b.1[c] = b.1[c].max(*qc);
                    }
                }
            }
        }
    }
    // the body runs the bone's whole length (bone Y), whatever the weights say
    for (b, bx) in bones.iter().zip(boxes.iter_mut()) {
        if let Some(bx) = bx {
            bx.0[1] = bx.0[1].min(0.0);
            bx.1[1] = bx.1[1].max(b.length);
        }
    }
    boxes
}

/// How deep `p` (armature space) is inside the box of torso bone `b` (shrunk 15% across the bone), and the point moved
/// out of it (through the nearest side, 3 cm clear); None when outside.
fn inside(p: V3, pose: &kiln_rig::Pose, b: usize, bx: &(V3, V3)) -> Option<(f32, V3)> {
    let m = pose.pose_mat[b];
    let q = bm::xform(&bm::inv4(&m), p);
    let (lo, hi) = bx;
    let mut best = (f32::INFINITY, 0usize, 0f32);
    for c in 0..3 {
        let ext = hi[c] - lo[c];
        // across the bone a shrunk box (skin is thin at the edges); along it the full length
        let m = if c == 1 { 0.0 } else { 0.15 * ext };
        let (a, z) = (lo[c] + m, hi[c] - m);
        if q[c] <= a || q[c] >= z {
            return None;
        }
        for (dist, to) in [(q[c] - lo[c], lo[c] - 0.03), (hi[c] - q[c], hi[c] + 0.03)] {
            if dist < best.0 {
                best = (dist, c, to);
            }
        }
    }
    let mut q2 = q;
    q2[best.1] = best.2;
    Some((best.0, bm::xform(&m, q2)))
}

/// Topmost bone of `i`'s limb chain (its parent is torso, a non-limb or none).
fn limb_root(bones: &[kiln_rig::rig::Bone], i: usize, limb: &[bool]) -> usize {
    let mut r = i;
    while let Some(p) = bones[r].parent {
        if !limb[p] {
            break;
        }
        r = p;
    }
    r
}

/// The deepest point of the chain rooted at `r` inside the body: (depth, point, its way out, torso bone).
fn deepest(
    pose: &kiln_rig::Pose,
    bones: &[kiln_rig::rig::Bone],
    r: usize,
    limb: &[bool],
    boxes: &[Option<(V3, V3)>],
) -> Option<(f32, V3, V3, usize)> {
    let mut best: Option<(f32, V3, V3, usize)> = None;
    for i in 0..bones.len() {
        if !limb[i] || limb_root(bones, i, limb) != r {
            continue;
        }
        let ts: &[f32] = if i == r {
            &[0.5, 0.75, 1.0]
        } else {
            &[0.0, 0.25, 0.5, 0.75, 1.0]
        };
        for &t in ts {
            let p = bm::lerp(pose.head[i], pose.tail[i], t);
            for (b, bx) in boxes.iter().enumerate() {
                let Some(bx) = bx else { continue };
                if let Some((d, out)) = inside(p, pose, b, bx) {
                    if best.is_none_or(|x| d > x.0) {
                        best = Some((d, p, out, b));
                    }
                }
            }
        }
    }
    best
}

/// Rotation taking direction `a` to direction `b` (column-major M3).
fn rot_between(a: V3, b: V3) -> [[f32; 3]; 3] {
    let (a, b) = (bm::norm(a), bm::norm(b));
    let v = bm::cross(a, b);
    let c = bm::dot(a, b);
    let s = bm::len(v);
    if s < 1e-6 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    bm::axis_angle_to_m3(bm::scale(v, 1.0 / s), s.atan2(c))
}

/// None: no skinned body to check against.
fn limbs(
    s: &Scene,
    dir: &Path,
    cache: &mut RigCache,
    arm: &Object,
    fr: &[Frame],
) -> Option<String> {
    let p0 = &fr[0].posed[&arm.id];
    let bones = &p0.rig.arm.bones;
    let boxes = torso_boxes(s, dir, cache, arm, p0);
    if boxes.iter().all(|b| b.is_none()) {
        return None;
    }
    let limb: Vec<bool> = bones
        .iter()
        .map(|b| b.def.deform && !named(&b.def.name, &TORSO) && !named(&b.def.name, &NOT_LIMB))
        .collect();
    let roots: Vec<usize> = (0..bones.len())
        .filter(|&i| limb[i] && limb_root(bones, i, &limb) == i)
        .collect();
    let mut out = String::new();
    for r in roots {
        let mut worst: Option<(f32, usize, V3, V3, usize)> = None;
        for (fi, f) in fr.iter().enumerate() {
            let Some(p) = f.posed.get(&arm.id) else {
                continue;
            };
            if let Some((d, pt, to, b)) = deepest(&p.pose, bones, r, &limb, &boxes) {
                if worst.is_none_or(|w| d > w.0) {
                    worst = Some((d, fi, pt, to, b));
                }
            }
        }
        let Some((d, fi, _, _, b)) = worst else {
            continue;
        };
        if d < 0.02 {
            continue;
        }
        let f = &fr[fi];
        let _ = write!(
            out,
            "\n! {}.{} goes {} into the body ({}.{}) at f{}: a limb through the body",
            arm.name,
            bones[r].def.name,
            cm(d),
            arm.name,
            bones[b].def.name,
            f.f
        );
        if let Some(l) = limb_fix(s, arm, f, r, &limb, &boxes) {
            out += &fix(&l);
        }
    }
    Some(out)
}

/// A pose key on limb root `r` at frame `f` rotating it about its head until its chain is out
/// of the body (up to 6 steps); None when that does not get it out.
fn limb_fix(
    s: &Scene,
    arm: &Object,
    f: &Frame,
    r: usize,
    limb: &[bool],
    boxes: &[Option<(V3, V3)>],
) -> Option<String> {
    let p = f.posed.get(&arm.id)?;
    let bones = &p.rig.arm.bones;
    let objw: Vec<M4> = s
        .objects
        .iter()
        .map(|o| riglower::to_rig(f.worlds.get(&o.id).unwrap_or(&math::IDENTITY)))
        .collect();
    let mut chans = p.chans.clone();
    let mut pose = p.pose.clone();
    let connect = bones[r].def.connect;
    for _ in 0..6 {
        let Some((_, pt, to, _)) = deepest(&pose, bones, r, limb, boxes) else {
            break;
        };
        let h = pose.head[r];
        let m = pose.pose_mat[r];
        let c = chans[r].to_mat4(connect);
        let pre = bm::mul4(&m, &bm::inv4(&c));
        let d = bm::m4_of(&rot_between(bm::sub(pt, h), bm::sub(to, h)));
        let mut th = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        bm::set_col3(&mut th, 3, h);
        let m2 = bm::mul4(&bm::mul4(&th, &bm::mul4(&d, &bm::inv4(&th))), &m);
        let c2 = bm::mul4(&bm::inv4(&pre), &m2);
        let r3 = bm::normalize3(&bm::m3_of(&c2));
        chans[r].rot = match chans[r].rot {
            Rot::Quat(_) => Rot::Quat(bm::m3_to_quat(&r3)),
            _ => {
                let ir: math::Mat3 =
                    std::array::from_fn(|i| std::array::from_fn(|j| r3[j][i] as f64));
                Rot::Euler(
                    math::mat3_to_euler(&ir).map(|x| x as f32),
                    kiln_rig::bmath::EulerOrder::Xyz,
                )
            }
        };
        pose = p.rig.evaluate(&chans, &p.world, &objw).ok()?;
    }
    if deepest(&pose, bones, r, limb, boxes).is_some_and(|x| x.0 >= 0.02) {
        return None;
    }
    let keyed = riglower::keys(&arm.rig)
        .get(&bones[r].def.name)
        .is_some_and(|k| k.iter().any(|k| k.rot.is_some()));
    let at = if keyed {
        format!(" frame={}", f.f)
    } else {
        String::new()
    };
    let rot = match chans[r].rot {
        Rot::Quat(q) => format!(
            "quat={}",
            q.iter()
                .map(|x| crate::text::short((*x as f64 * 1e4).round() / 1e4))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Rot::Euler(e, _) => {
            // unwrapped next to the current angles, so the fix adds no flip of its own
            let cur = match p.chans[r].rot {
                Rot::Euler(c, _) => c,
                _ => e,
            };
            let e: [f64; 3] = std::array::from_fn(|i| {
                let t = std::f32::consts::TAU;
                (e[i] + t * ((cur[i] - e[i]) / t).round()) as f64
            });
            format!("rot={}", deg3(e))
        }
        Rot::AxisAngle(..) => return None,
    };
    Some(format!("pose {}.{}{at} {rot}", arm.name, bones[r].def.name))
}

/// How far the foot that carries a walk slides, when that is a good part of the way. The heel and the toe of every foot are
/// looked at apart, and what counts is the stillest one of those within 3 cm of the lowest. Steps where all feet are in the
/// air do not count, nor does a figure whose feet do not walk (it rides).
fn carrying(s: &Scene, arm: &Object, fr: &[Frame]) -> Option<String> {
    let bones = &fr.first()?.posed.get(&arm.id)?.rig.arm.bones;
    let feet: Vec<usize> = (0..bones.len()).filter(|&i| named(&bones[i].def.name, &FEET)).collect();
    if feet.len() < 2 {
        return None;
    }
    let flat = |a: V3, b: V3| (a[0] - b[0]).hypot(a[1] - b[1]);
    let root = |f: &Frame| {
        let m = f.worlds.get(&arm.id).copied().unwrap_or(math::IDENTITY);
        [m[0][3] as f32, m[1][3] as f32, 0.0]
    };
    let ends: Vec<Vec<V3>> = fr
        .iter()
        .map(|f| f.posed.get(&arm.id).map_or(vec![], |p| feet.iter().flat_map(|&i| <[V3; 2]>::from(p.bone_world(i))).collect()))
        .collect();
    let low: Vec<f32> = ends.iter().map(|e| e.iter().map(|p| p[2]).fold(f32::MAX, f32::min)).collect();
    let near = (s.timeline.fps * 0.5).ceil() as usize;
    let air = |k: usize| low[k] > low[k.saturating_sub(near)..(k + near + 1).min(low.len())].iter().copied().fold(f32::MAX, f32::min) + 0.03;
    let (mut slid, mut way, mut steps) = (0f32, 0f32, 0f32);
    for k in 0..fr.len() - 1 {
        let (a, b) = (&ends[k], &ends[k + 1]);
        let (r0, r1) = (root(&fr[k]), root(&fr[k + 1]));
        way += flat(r0, r1);
        if a.len() != b.len() || a.is_empty() {
            continue;
        }
        steps += flat(bm::sub(a[0], r0), bm::sub(b[0], r1));
        if air(k) || air(k + 1) {
            continue;
        }
        let down = |i: &usize| a[*i][2] <= low[k] + 0.03 && b[*i][2] <= low[k + 1] + 0.03;
        slid += (0..a.len()).filter(down).map(|i| flat(a[i], b[i])).min_by(f32::total_cmp).unwrap_or(0.0);
    }
    (way > 0.5 && steps > 0.2 * way && slid > 0.1 && slid > 0.15 * way).then(|| {
        format!("\n! {}: the carrying foot slides {:.0} % of the way ({} of {})", arm.name, 100.0 * slid / way, cm(slid), cm(way))
    })
}

/// `ik` whose end stays off a target it could reach: its bones lie in one line at rest, so the solver (Blender's) has no side to
/// bend them to, or it starts so far off that the solver stops on the way.
fn missed(s: &Scene, arm: &Object, fr: &[Frame]) -> String {
    let mut out = String::new();
    let Some(p) = fr.first().and_then(|f| f.posed.get(&arm.id)) else { return out };
    let bones = &p.rig.arm.bones;
    let way = |i: usize| bm::norm(bm::sub(bones[i].def.tail, bones[i].def.head));
    for (i, cons) in p.rig.cons.iter().enumerate() {
        for c in cons {
            let (ConKind::Ik(ik), Target::Object(t)) = (c.kind, c.target) else { continue };
            let from = if ik.use_tail { Some(i) } else { bones[i].parent };
            let n = if ik.chain == 0 { usize::MAX } else { ik.chain as usize };
            let chain: Vec<usize> = std::iter::successors(from, |&b| bones[b].parent).take(n).collect();
            let Some(&root) = chain.last().filter(|_| chain.len() > 1 && c.influence > 0.99) else { continue };
            let line = chain.windows(2).all(|w| bm::dot(way(w[0]), way(w[1])) >= 0.99995);
            // how far its end is off, when the target is not further than the limb is long
            let off = |f: &Frame| -> Option<f32> {
                let p = f.posed.get(&arm.id)?;
                let ends = |i: usize| p.bone_world(i);
                let (h, e) = ends(i);
                let m = f.worlds.get(&s.objects.get(t)?.id)?;
                let goal = [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32];
                let long: f32 = chain.iter().map(|&b| bm::len(bm::sub(ends(b).1, ends(b).0))).sum();
                let near = bm::len(bm::sub(goal, ends(root).0)) < 0.995 * long;
                near.then(|| bm::len(bm::sub(if ik.use_tail { e } else { h }, goal)))
            };
            let worst = fr.iter().filter_map(|f| Some((off(f)?, f.f))).max_by(|a, b| a.0.total_cmp(&b.0));
            let Some((d, f)) = worst.filter(|w| w.0 > 0.01) else { continue };
            let why = if line {
                "ik cannot bend a limb that is straight at rest"
            } else {
                "ik stops on the way"
            };
            let what = if line {
                "move the joint between 3 cm to the side it bends to, then fit again".into()
            } else {
                format!("turn {}.{} towards the target with a pose line first", arm.name, bones[root].def.name)
            };
            let _ = write!(out, "\n! {}.{}: {why}, its end is {} off its target at f{f}; {what}", arm.name, bones[i].def.name, cm(d));
        }
    }
    out
}

/// None: no foot bones.
///
/// ```
/// // a foot pushed back 4 cm a frame while the rig travels 2: it slides 2 cm a frame; travel ×2 plants it
/// let src = "kiln 1\nscene s\ntimeline frames=0..20\nobj Rig\nbone Rig.foot head=0,0,0 tail=0.1,0,0\n\
///     pose Rig.foot frame=0 loc=0,0,0\npose Rig.foot frame=20 loc=0,-0.8,0\nclip walk\ntrack walk Rig.pos linear 0:0,0,0 20:0.4,0,0\n";
/// let s = kiln_lang::parse(src).unwrap();
/// let anim = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
/// let t = kiln_mcp::rigcheck::lines(&s, &anim, std::path::Path::new("."), &mut Default::default());
/// assert!(t.contains("! Rig.foot slides 40 cm over f0..20 while planted"), "{t}");
/// assert!(t.contains("(travel ×2 plants it)⟨fix key Rig frame=0 pos=0,0,0 clear=true⟩⟨fix key Rig frame=20 pos=0.8,0,0⟩"), "{t}");
/// ```
fn feet(anim: &Anim, arm: &Object, fr: &[Frame]) -> Option<String> {
    let p0 = &fr[0].posed[&arm.id];
    let bones = &p0.rig.arm.bones;
    if !bones.iter().any(|b| named(&b.def.name, &FEET)) {
        return None;
    }
    let root = |f: &Frame| {
        let m = f.worlds.get(&arm.id).copied().unwrap_or(math::IDENTITY);
        [m[0][3] as f32, m[1][3] as f32, 0.0]
    };
    // planted spans: (bone, first frame index, last, per step (foot move, root move))
    type Span = (usize, usize, usize, Vec<(V3, V3)>);
    let mut spans: Vec<Span> = vec![];
    for i in (0..bones.len()).filter(|&i| named(&bones[i].def.name, &FEET)) {
        // heel and toe of the foot at every frame
        let ends: Vec<Option<[V3; 2]>> = fr.iter().map(|f| Some(f.posed.get(&arm.id)?.bone_world(i).into())).collect();
        let Some(ground) = ends.iter().flatten().flatten().map(|p| p[2]).min_by(f32::total_cmp) else {
            continue;
        };
        // the end that is down at a frame and the next one, the stiller one when both are: a foot rolls from heel to toe
        let step = |k: usize| -> Option<V3> {
            let (a, b) = (ends[k]?, ends[k + 1]?);
            let down = |e: &usize| a[*e][2] - ground < 0.015 && b[*e][2] - ground < 0.015 && (b[*e][2] - a[*e][2]).abs() < 0.006;
            let way = |e: usize| [b[e][0] - a[e][0], b[e][1] - a[e][1], 0.0];
            (0..2).filter(down).map(way).min_by(|x, y| bm::len(*x).total_cmp(&bm::len(*y)))
        };
        let mut cur: Option<Span> = None;
        for k in 0..fr.len().saturating_sub(1) {
            if let Some(way) = step(k) {
                let (r0, r1) = (root(&fr[k]), root(&fr[k + 1]));
                let st = (way, bm::sub(r1, r0));
                let c = cur.get_or_insert((i, k, k, vec![]));
                c.2 = k + 1;
                c.3.push(st);
            } else if let Some(c) = cur.take() {
                spans.push(c);
            }
        }
        spans.extend(cur);
    }
    spans.retain(|s| s.3.len() >= 3);
    // slide of a span when the travel is scaled by k
    let slide = |sp: &Span, k: f32| -> f32 {
        sp.3.iter()
            .map(|(d, v)| bm::len(bm::add(*d, bm::scale(*v, k - 1.0))))
            .sum()
    };
    let mut out = String::new();
    let mut worst: HashMap<usize, (f32, usize)> = HashMap::new();
    for (n, sp) in spans.iter().enumerate() {
        let s = slide(sp, 1.0);
        if s > 0.05 && worst.get(&sp.0).is_none_or(|w| s > w.0) {
            worst.insert(sp.0, (s, n));
        }
    }
    if worst.is_empty() {
        return Some(out);
    }
    let mut ws: Vec<(usize, (f32, usize))> = worst.into_iter().collect();
    ws.sort_by_key(|w| w.0);
    // the travel that keeps planted feet still: k·V + (S - V) ≈ 0 over every planted step
    let (sv, vv) = spans
        .iter()
        .flat_map(|s| &s.3)
        .fold((0f32, 0f32), |a, (d, v)| {
            (a.0 + bm::dot(*d, *v), a.1 + bm::dot(*v, *v))
        });
    let k = if vv > 1e-4 { 1.0 - sv / vv } else { 1.0 };
    let after = spans.iter().map(|sp| slide(sp, k)).fold(0f32, f32::max);
    let fixes = if after < 0.05 {
        travel_fix(anim, arm, k)
    } else {
        None
    };
    let last = ws.len() - 1;
    for (j, (i, (s, n))) in ws.iter().enumerate() {
        let sp = &spans[*n];
        let _ = write!(
            out,
            "\n! {}.{} slides {} over f{}..{} while planted (its low end within 1.5 cm of the ground): foot sliding",
            arm.name,
            bones[*i].def.name,
            cm(*s),
            fr[sp.1].f,
            fr[sp.2].f
        );
        if j < last {
            continue;
        }
        match &fixes {
            Some(f) => {
                let _ = write!(out, " (travel ×{} plants it)", num(k));
                for x in f {
                    out += &fix(x);
                }
            }
            None if vv <= 1e-4 => {
                out += " (the rig does not travel: key the foot still while it is down)"
            }
            None => {
                let _ = write!(
                    out,
                    " (travel ×{} would leave {}: the foot moves within the cycle, so key it still while it is down)",
                    num(k),
                    cm(after)
                );
            }
        }
    }
    Some(out)
}

/// The armature's travel re-keyed as a straight line `k` times as long, when its keyed position
/// is a straight line (2 cm) from the first key to the last.
fn travel_fix(anim: &Anim, arm: &Object, k: f32) -> Option<Vec<String>> {
    if !(0.2..=3.0).contains(&k) || (k - 1.0).abs() < 0.02 {
        return None;
    }
    let t = anim
        .tracks
        .get(&arm.id)?
        .iter()
        .find(|t| t.prop == Prop::Pos)?;
    let (t0, t1) = (*t.times.first()?, *t.times.last()?);
    let (a, b) = (
        kiln_io::extras::sample(t, t0),
        kiln_io::extras::sample(t, t1),
    );
    if t1 - t0 < 1.0 || a.len() < 3 || b.len() < 3 {
        return None;
    }
    let mut f = t0;
    while f <= t1 {
        let p = kiln_io::extras::sample(t, f);
        let u = (f - t0) / (t1 - t0);
        let dev: f32 = (0..3)
            .map(|c| (p[c] - (a[c] + (b[c] - a[c]) * u)).powi(2))
            .sum::<f32>()
            .sqrt();
        if dev > 0.02 {
            return None;
        }
        f += 1.0;
    }
    let e: Vec<f32> = (0..3).map(|c| a[c] + k * (b[c] - a[c])).collect();
    let v = |x: &[f32]| {
        x.iter()
            .map(|v| crate::text::short((*v as f64 * 1e3).round() / 1e3))
            .collect::<Vec<_>>()
            .join(",")
    };
    Some(vec![
        format!(
            "key {} frame={} pos={} clear=true",
            crate::text::quote(&arm.name),
            num(t0),
            v(&a)
        ),
        format!(
            "key {} frame={} pos={}",
            crate::text::quote(&arm.name),
            num(t1),
            v(&e)
        ),
    ])
}

/// `what=joints` for rig lines: each bone's world head and tail (Blender's
/// `matrix_world @ pose_bone.head/tail`) at `frames`, then the rig checks. `sel` names bones
/// (`Arm.bone` or `bone`) or the armature; None = all.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj Rig pos=1,0,0\nbone Rig.a head=0,0,0 tail=0,0,1\nbone Rig.b head=0,0,1 tail=0,0,2 parent=a connect\npose Rig.a rot=90,0,0\n").unwrap();
/// let t = kiln_mcp::rigcheck::joints(&s, &kiln_oracle::Anim::default(), None, &[0]);
/// assert!(t.contains("\nRig.b (parent a) head 1,-1,0 tail 1,-2,0 len 1"), "{t}");
/// ```
pub fn joints(s: &Scene, anim: &Anim, sel: Option<&[String]>, frames: &[i32]) -> String {
    let mut out = String::new();
    let fr: Vec<Frame> = frames
        .iter()
        .map(|&f| {
            let worlds = anim.pose(s, f as f32);
            let (posed, warn) = riglower::pose_all(s, &worlds, f as f32);
            for w in warn {
                let _ = write!(out, "\n! {w}");
            }
            Frame { f, worlds, posed }
        })
        .collect();
    let v3 = |v: V3| {
        v.iter()
            .map(|x| crate::text::short((*x as f64 * 1e3).round() / 1e3))
            .collect::<Vec<_>>()
            .join(",")
    };
    for arm in s.objects.iter().filter(|o| !o.rig.is_empty()) {
        let Some(p0) = fr.first().and_then(|f| f.posed.get(&arm.id)) else {
            continue;
        };
        let bones = &p0.rig.arm.bones;
        let all = sel.is_none_or(|v| v.contains(&arm.name));
        let users: Vec<&str> = s
            .objects
            .iter()
            .filter(|o| o.armature == Some(arm.id))
            .map(|o| o.name.as_str())
            .collect();
        let kids: Vec<String> = s
            .objects
            .iter()
            .filter(|o| o.parent == Some(arm.id) && o.parent_bone.is_some())
            .map(|o| format!("{} on {}", o.name, o.parent_bone.as_deref().unwrap_or("")))
            .collect();
        let _ = write!(
            out,
            "\nrig {} ({} bones{}{}): head / tail world m",
            arm.name,
            bones.len(),
            if users.is_empty() {
                String::new()
            } else {
                format!(", deforms {}", users.join(","))
            },
            if kids.is_empty() {
                String::new()
            } else {
                format!(", carries {}", kids.join(", "))
            }
        );
        for (i, b) in bones.iter().enumerate() {
            let full = format!("{}.{}", arm.name, b.def.name);
            if !all && !sel.is_some_and(|v| v.iter().any(|n| *n == full || *n == b.def.name)) {
                continue;
            }
            let each: Vec<String> = fr
                .iter()
                .map(|f| match f.posed.get(&arm.id) {
                    Some(p) => {
                        let (h, t) = p.bone_world(i);
                        format!(
                            "head {} tail {} len {}",
                            v3(h),
                            v3(t),
                            crate::text::short((bm::len(bm::sub(t, h)) as f64 * 1e3).round() / 1e3)
                        )
                    }
                    None => "?".into(),
                })
                .collect();
            let parent = b
                .def
                .parent
                .as_ref()
                .map(|p| format!(" (parent {p})"))
                .unwrap_or_default();
            if each.iter().all(|x| *x == each[0]) {
                let _ = write!(out, "\n{full}{parent} {}", each[0]);
            } else {
                let per: Vec<String> = fr
                    .iter()
                    .zip(&each)
                    .map(|(f, x)| format!("f{} {x}", f.f))
                    .collect();
                let _ = write!(out, "\n{full}{parent} {}", per.join(" | "));
            }
        }
    }
    out
}

/// `what=keys` for rig lines: per armature, the keyed bones, channels, key counts and span.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj Rig\nbone Rig.a head=0,0,0 tail=0,0,1\npose Rig.a frame=0 rot=0,0,0 interp=step\npose Rig.a frame=12 rot=0,0,30 interp=step\n").unwrap();
/// assert_eq!(kiln_mcp::rigcheck::keys(&s), "\nrig Rig: 1 of 1 bones keyed f0..12 (pose lines): a rot ×2 step");
/// ```
pub fn keys(s: &Scene) -> String {
    let mut out = String::new();
    for arm in s.objects.iter().filter(|o| !o.rig.is_empty()) {
        let nb = kiln_lang::rig::bone_names(&arm.rig).len();
        let mut ks: Vec<_> = riglower::keys(&arm.rig).into_iter().collect();
        if ks.is_empty() {
            let _ = write!(
                out,
                "\nrig {}: {nb} bones, no bone keys (pose lines without frame= hold still)",
                arm.name
            );
            continue;
        }
        ks.sort_by(|a, b| a.0.cmp(&b.0));
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        let each: Vec<String> = ks
            .iter()
            .map(|(b, k)| {
                lo = lo.min(k[0].frame);
                hi = hi.max(k[k.len() - 1].frame);
                let mut ch = vec![];
                if k.iter().any(|k| k.loc.is_some()) {
                    ch.push("loc");
                }
                if k.iter().any(|k| k.rot.is_some()) {
                    ch.push("rot");
                }
                if k.iter().any(|k| k.scale.is_some()) {
                    ch.push("scale");
                }
                let step = if k.iter().all(|k| k.step) {
                    " step"
                } else {
                    ""
                };
                format!("{b} {} ×{}{step}", ch.join("+"), k.len())
            })
            .collect();
        let _ = write!(
            out,
            "\nrig {}: {} of {nb} bones keyed f{}..{} (pose lines): {}",
            arm.name,
            ks.len(),
            num(lo),
            num(hi),
            each.join(", ")
        );
    }
    out
}
