//! What the camera sees over time: framing at every asked frame, and things that leave the picture while a film runs.
use crate::text::quote;
use kiln_ir::math::Mat4;
use kiln_ir::phys::BodyKind;
use kiln_ir::{Id, ObjKind, Object, Scene};
use kiln_oracle::geo::xform;
use kiln_oracle::report::{self, num};
use kiln_oracle::{self as oracle, Anim, CamView, Geo, Inst, Subject};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The scene at a frame, and the camera that films it.
pub struct View {
    pub frame: i32,
    pub geo: Arc<Geo>,
    pub cam: Option<CamView>,
}

/// `f1 X | f24 Y`, or the one value when it stays the same; a value nobody has is `-`.
///
/// ```
/// let v = |a: &str, b: &str| kiln_mcp::view::over_time(&[(1, a.to_string()), (24, b.to_string())]);
/// assert_eq!(v("on Floor", "on Floor"), "on Floor");
/// assert_eq!(v("on Floor", ""), "f1 on Floor | f24 -");
/// ```
pub fn over_time(at: &[(i32, String)]) -> String {
    match at.first() {
        Some(a) if at.iter().all(|x| x.1 == a.1) => a.1.clone(),
        _ => {
            let v = at.iter().map(|(f, t)| {
                let t = if t.is_empty() { "-" } else { t };
                format!("f{f} {t}")
            });
            v.collect::<Vec<_>>().join(" | ")
        }
    }
}

/// Where a thing without a mesh is in the picture.
pub(crate) fn point(c: &CamView, at: Option<[f32; 3]>) -> String {
    match at.and_then(|p| c.project(p)) {
        Some((u, v, d)) if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) => format!(
            "c={},{} dist={}",
            num(u * 100.0, 0),
            num(v * 100.0, 0),
            num(d, 2)
        ),
        Some(_) => "out of frame".into(),
        None => "behind cam".into(),
    }
}

fn place(w: &HashMap<Id, Mat4>, id: Id) -> Option<[f32; 3]> {
    let m = w.get(&id)?;
    Some([m[0][3] as f32, m[1][3] as f32, m[2][3] as f32])
}

/// Framing of `id` at every view.
pub(crate) fn framing(views: &[View], id: Id) -> String {
    let at = views.iter().map(|v| {
        let t = match (&v.cam, v.geo.inst(id)) {
            (Some(c), Some(k)) => report::framing(&v.geo, &oracle::framing(&v.geo, c, k)),
            (Some(c), None) => point(c, place(&v.geo.world, id)),
            _ => String::new(),
        };
        (v.frame, t)
    });
    over_time(&at.collect::<Vec<_>>())
}

/// The subject of the first view that has one (`sel`: these things), followed through all views; warnings once, with
/// their frames. Also the ids it is made of.
pub(crate) fn subject(views: &[View], sel: Option<&[Id]>) -> (String, Vec<Id>) {
    let of = |v: &View, ids: &[Id]| -> Option<Subject> {
        let ix: Vec<usize> = ids.iter().filter_map(|id| v.geo.inst(*id)).collect();
        oracle::subject_of(&v.geo, v.cam.as_ref()?, &ix)
    };
    let own = |v: &View| oracle::subject(&v.geo, v.cam.as_ref()?);
    let ids: Vec<Id> = match sel {
        Some(s) => s.to_vec(),
        None => {
            let first = views.iter().find_map(|v| Some((v, own(v)?)));
            let named = |v: &View, s: Subject| -> Vec<Id> {
                let i = v.geo.insts.iter().filter(|i| s.names.contains(&i.name));
                i.map(|i| i.id).collect()
            };
            first.map(|(v, s)| named(v, s)).unwrap_or_default()
        }
    };
    let mut head = String::new();
    let mut at: Vec<(i32, String)> = vec![];
    // (what it is about, the first text, its frames)
    let mut warn: Vec<(String, String, Vec<i32>)> = vec![];
    let mut n = 0;
    for v in views {
        let Some(s) = of(v, &ids) else {
            let now = own(v).filter(|_| sel.is_none());
            let now = now.map(|s| format!(", now {}", s.names.join(",")));
            at.push((v.frame, format!("out of frame{}", now.unwrap_or_default())));
            continue;
        };
        n += 1;
        let t = oracle::subject_lines(&s);
        let mut l = t.lines();
        let (name, rest) = l
            .next()
            .and_then(|l| l.split_once(": c="))
            .unwrap_or(("", ""));
        if head.is_empty() {
            head = name.into();
        }
        at.push((v.frame, format!("c={rest}")));
        for w in l {
            let about = w.split(|c: char| c.is_ascii_digit() || "+-:".contains(c));
            let about = about.take(1).collect::<String>();
            match warn.iter_mut().find(|x| x.0 == about) {
                Some(x) => x.2.push(v.frame),
                None => warn.push((about, w.into(), vec![v.frame])),
            }
        }
    }
    if n == 0 {
        return (String::new(), ids);
    }
    let mut t = format!("{head}: {}", over_time(&at));
    for (_, w, f) in warn {
        t += "\n";
        t += &w;
        if f.len() < views.len() {
            let f: Vec<String> = f.iter().map(i32::to_string).collect();
            t += &format!(" (at f{})", f.join(","));
        }
    }
    (t, ids)
}

/// A thing that was in the picture and went out of it, without a cut in between.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Left {
    pub name: String,
    pub cam: String,
    pub frame: i32,
    /// Known only from the asked frames: out at the latest then.
    pub by: bool,
    pub side: &'static str,
    /// It comes back.
    pub back: Option<i32>,
}

/// `None`: in the picture (or partly), else the side it is out at.
fn out_at(c: &CamView, points: impl Iterator<Item = [f32; 3]>) -> Option<&'static str> {
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    let (mut front, mut behind) = (false, false);
    for p in points {
        match c.project(p) {
            Some((u, v, _)) => {
                front = true;
                lo = [lo[0].min(u), lo[1].min(v)];
                hi = [hi[0].max(u), hi[1].max(v)];
            }
            None => behind = true,
        }
    }
    match (front, behind) {
        (false, _) => Some("behind the camera"),
        // it reaches past the lens: no telling from its points
        (true, true) => None,
        _ if hi[0] <= 0.0 => Some("left"),
        _ if lo[0] >= 1.0 => Some("right"),
        _ if hi[1] <= 0.0 => Some("top"),
        _ if lo[1] >= 1.0 => Some("bottom"),
        _ => None,
    }
}

/// Points that hold a mesh in its own axes: all of a small one, else the corners of its bounds.
fn hull(i: &Inst) -> Vec<[f32; 3]> {
    if i.mesh.verts.len() <= 600 {
        return i.mesh.verts.clone();
    }
    let b = &i.mesh.bb;
    let at = |k: usize, a: usize| if k >> a & 1 == 0 { b.min[a] } else { b.max[a] };
    (0..8).map(|k| [at(k, 0), at(k, 1), at(k, 2)]).collect()
}

/// In or out, frame by frame, for one thing.
#[derive(Default)]
struct Track {
    seen: bool,
    left: Option<Left>,
}

impl Track {
    /// `cut`: another camera films than at the frame before.
    fn step(
        &mut self,
        name: &str,
        cam: &CamView,
        (frame, by, cut): (i32, bool, bool),
        out: Option<&'static str>,
    ) {
        if cut {
            self.seen = false;
        }
        match (out, &mut self.left) {
            (None, l) => {
                self.seen = true;
                if let Some(l) = l.as_mut().filter(|l| l.back.is_none()) {
                    l.back = Some(frame);
                }
            }
            (Some(side), None) if self.seen => {
                self.left = Some(Left {
                    name: name.into(),
                    cam: cam.name.clone(),
                    frame,
                    by,
                    side,
                    back: None,
                })
            }
            // gone again after it came back: it is gone
            (Some(_), Some(l)) if self.seen && l.back.is_some() => l.back = None,
            (Some(_), _) => self.seen = false,
        }
    }
}

/// Who of `ids` leaves the picture between two frames, read at every frame (at most 240 of them). `geo` gives the shapes;
/// they move as a whole.
pub(crate) fn leaves(
    s: &Scene,
    anim: &Anim,
    geo: &Geo,
    ids: &[Id],
    (a, b): (i32, i32),
) -> Vec<Left> {
    let things: Vec<(&Inst, Vec<[f32; 3]>)> = ids
        .iter()
        .filter_map(|id| geo.inst(*id))
        .take(64)
        .map(|k| (&geo.insts[k], hull(&geo.insts[k])))
        .collect();
    let mut tracks: Vec<Track> = things.iter().map(|_| Track::default()).collect();
    let step = ((b - a) / 240 + 1).max(1);
    let mut last = None;
    let mut f = a;
    while f <= b && !things.is_empty() {
        let w = anim.pose(s, f as f32);
        if let Some(c) = CamView::active(s, anim, &w, f) {
            let cut = last.is_some_and(|l| l != c.id);
            last = Some(c.id);
            for ((i, h), t) in things.iter().zip(&mut tracks) {
                let Some(m) = w.get(&i.id) else { continue };
                let hidden = anim.value(i.id, kiln_ir::Prop::Vis, f as f32);
                if hidden.is_some_and(|v| v < 0.5) {
                    // gone on purpose
                    t.seen = false;
                    continue;
                }
                let out = out_at(&c, h.iter().map(|p| xform(m, *p)));
                t.step(&i.name, &c, (f, false, cut), out);
            }
        }
        // the last frame is always looked at
        f = if f < b { (f + step).min(b) } else { b + 1 };
    }
    tracks.into_iter().filter_map(|t| t.left).collect()
}

/// [`leaves`] from the asked frames alone, for things that bend.
pub(crate) fn leaves_seen(views: &[View], ids: &[Id]) -> Vec<Left> {
    let one = |id: &Id| {
        let mut t = Track::default();
        let mut last = None;
        for v in views {
            let (Some(c), Some(k)) = (&v.cam, v.geo.inst(*id)) else {
                continue;
            };
            let i = &v.geo.insts[k];
            let cut = last.is_some_and(|l| l != c.id);
            last = Some(c.id);
            let out = out_at(c, i.mesh.verts.iter().map(|p| xform(&i.m, *p)));
            t.step(&i.name, c, (v.frame, true, cut), out);
        }
        t.left
    };
    ids.iter().filter_map(one).collect()
}

/// Does every camera go where its keys say? Constraints and bones are worked out for one frame at a time, elsewhere.
pub(crate) fn plain_cams(s: &Scene) -> bool {
    let bound = |mut id: Id| {
        for _ in 0..64 {
            let Some(o) = s.object(id) else { return false };
            if !o.cons.is_empty() || o.parent_bone.is_some() {
                return true;
            }
            match o.parent {
                Some(p) => id = p,
                None => return false,
            }
        }
        true
    };
    let mut cams = s
        .objects
        .iter()
        .filter(|o| matches!(o.kind, ObjKind::Camera(_)));
    !cams.any(|o| bound(o.id))
}

/// A thing that keeps its shape and goes where its keys or its body take it.
pub(crate) fn rigid(o: &Object) -> bool {
    let soft = o.phys.as_ref().is_some_and(|p| p.bends());
    let skin = matches!(&o.kind, ObjKind::Mesh(m) if m.skin.is_some() || !m.morph.is_empty());
    !soft && !skin && o.armature.is_none() && o.cons.is_empty() && o.parent_bone.is_none()
}

/// The sea that instance `k` lies on, unless the thing below it, `on`, is carried too: water is no mesh, so `on` cannot say it.
pub(crate) fn sea_below<'a>(s: &'a Scene, geo: &Geo, k: usize, on: &oracle::Support) -> Option<&'a str> {
    let under = match on {
        oracle::Support::Nothing => None,
        oracle::Support::Floats(j, _) => Some(geo.insts[*j].id),
        _ => return None,
    };
    let (sea, _) = s.floats_on(geo.insts[k].id)?;
    under.is_none_or(|j| s.floats_on(j).is_none()).then_some(sea.name.as_str())
}

/// [`report::support`], where what lies on a sea stands on that.
pub(crate) fn stands(s: &Scene, geo: &Geo, k: usize, on: oracle::Support) -> String {
    match sea_below(s, geo, k, &on) {
        Some(sea) => format!("on {sea}"),
        None => report::support(geo, on),
    }
}

/// There for others to stand on: solid and at rest, or the widest thing of the scene and flat.
pub(crate) fn ground(o: &Object, geo: &Geo, k: usize) -> bool {
    let b = o.phys.as_ref().and_then(|p| p.body.as_ref());
    let side = |i: &Inst, k: usize| i.bb.max[k] - i.bb.min[k];
    let area = |i: &Inst| side(i, 0) * side(i, 1);
    let i = &geo.insts[k];
    let flat = side(i, 2) <= 0.1 * side(i, 0).min(side(i, 1));
    b.is_some_and(|b| b.kind == BodyKind::Passive)
        || flat && area(i) >= 1.0 && geo.insts.iter().all(|x| x.unseen || area(x) <= area(i) * 1.001)
}

/// Things that are elsewhere at another view.
pub(crate) fn moving(views: &[View]) -> HashSet<Id> {
    let Some((first, rest)) = views.split_first() else {
        return HashSet::new();
    };
    let far = |a: &Mat4, b: &Mat4| (0..3).any(|i| (a[i][3] - b[i][3]).abs() > 1e-3);
    let moved = |i: &&Inst| {
        let a = first.geo.world.get(&i.id);
        rest.iter().any(|v| match (a, v.geo.world.get(&i.id)) {
            (Some(a), Some(b)) => far(a, b),
            _ => false,
        })
    };
    first.geo.insts.iter().filter(moved).map(|i| i.id).collect()
}

/// The `!` line about things that leave the picture, empty when none does.
pub(crate) fn left_line(mut v: Vec<Left>) -> String {
    v.sort_by_key(|l| l.frame);
    let say = |l: &Left| {
        let back = l.back.map_or(String::new(), |b| format!(", back at f{b}"));
        let by = if l.by { "by" } else { "at" };
        let side = match l.side {
            s @ "behind the camera" => s.into(),
            s => format!("at the {s}"),
        };
        format!("{by} f{} ({side}{back})", l.frame)
    };
    let how = |l: &Left, of: &str| {
        let cam = quote(&l.cam);
        format!("follow it (move {cam} look of={of}), widen the view or end the shot before")
    };
    match v.as_slice() {
        [] => String::new(),
        [l] => {
            let n = quote(&l.name);
            format!("\n! {n} leaves the frame {}: {}", say(l), how(l, &n))
        }
        v => {
            let mut t: Vec<String> = v
                .iter()
                .take(4)
                .map(|l| format!("{} {}", quote(&l.name), say(l)))
                .collect();
            if v.len() > 4 {
                t.push(format!("+{} more", v.len() - 4));
            }
            format!(
                "\n! {} things leave the frame: {}: {}",
                v.len(),
                t.join(", "),
                how(&v[0], "<one>")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kiln: &str, names: &[&str], to: i32) -> Vec<Left> {
        let s = kiln_lang::parse(&format!("kiln 1\nscene s\nrender res=200x100\n{kiln}")).unwrap();
        let mut a = kiln_io::glb::Assets::new(".");
        let anim = Anim::load(&s, &mut a);
        let g = Geo::build(&s, &anim, &mut kiln_oracle::MeshCache::new("."), 1);
        let ids: Vec<Id> = names
            .iter()
            .map(|n| s.find(kiln_ir::Kind::Object, n).unwrap())
            .collect();
        leaves(&s, &anim, &g, &ids, (1, to))
    }

    const BALL: &str = "timeline fps=24 frames=1..100\nmesh b sphere r=0.1\nobj Ball mesh=b\ncam Cam lens=50 sensor=36 pos=0,-10,0 rot=90,0,0\nclip Go\n";

    #[test]
    fn a_thing_that_goes_out_is_named_with_its_frame_and_side() {
        // the picture is 7.2 m wide at 10 m: the middle is 3.7 m off at frame 38
        let v = run(
            &format!("{BALL}track Go Ball.pos linear 1:0,0,0 100:9.9,0,0\n"),
            &["Ball"],
            100,
        );
        assert_eq!((v.len(), v[0].side, v[0].back), (1, "right", None), "{v:?}");
        assert!((37..=40).contains(&v[0].frame), "{v:?}");
        let t = left_line(v);
        assert!(
            t.starts_with("\n! Ball leaves the frame at f3") && t.contains("at the right"),
            "{t}"
        );
        // there and back
        let v = run(
            &format!("{BALL}track Go Ball.pos linear 1:0,0,0 50:-9,0,0 100:0,0,0\n"),
            &["Ball"],
            100,
        );
        assert!(v[0].side == "left" && v[0].back.is_some(), "{v:?}");
        // it only comes in
        let v = run(
            &format!("{BALL}track Go Ball.pos linear 1:9,0,0 100:0,0,0\n"),
            &["Ball"],
            100,
        );
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn a_camera_that_follows_keeps_it_and_a_cut_is_no_leaving() {
        let go = format!("{BALL}track Go Ball.pos linear 1:0,0,0 100:9.9,0,0\n");
        let v = run(&format!("{go}move Cam look of=Ball\n"), &["Ball"], 100);
        assert!(v.is_empty(), "{v:?}");
        let two = format!(
            "{BALL}cam Away pos=50,0,0 rot=90,0,0\nshot a frames=1..50 cam=Cam\nshot b frames=51..100 cam=Away\n"
        );
        assert!(run(&two, &["Ball"], 100).is_empty());
    }

    #[test]
    fn many_things_make_one_line() {
        let l = |n: &str, frame| Left {
            name: n.into(),
            cam: "Cam".into(),
            frame,
            by: false,
            side: "left",
            back: None,
        };
        let v = ["A", "B", "C", "D", "E", "F"];
        let t = left_line(v.iter().zip(2..).map(|(n, f)| l(n, f)).collect());
        assert!(
            t.starts_with("\n! 6 things leave the frame: A at f2") && t.contains("+2 more"),
            "{t}"
        );
        assert_eq!(t.lines().count(), 2);
    }
}
