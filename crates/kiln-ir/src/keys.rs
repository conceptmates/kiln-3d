//! Keys that change nothing: a track may name any object and any property, so what no renderer can show is said aloud.
use crate::moves::MoveKind;
use crate::{Ibm, Id, Light, LightKind, MeshSrc, ObjKind, Object, Proj, Prop, Scene, Skin, Track};
use std::collections::HashSet;

/// What the keys of a thing move besides itself.
struct Held {
    /// Another thing hangs on it, films it, or is built from it.
    all: HashSet<Id>,
    /// A constraint or an IK chain looks at its place, and at nothing else of it.
    place: HashSet<Id>,
}

impl Held {
    fn of(&self, id: Id) -> [bool; 2] {
        [self.all.contains(&id), self.place.contains(&id)]
    }
}

fn held(s: &Scene) -> Held {
    let own = ["track", "bind", "cam"];
    let mut all: HashSet<Id> = s.refs().into_iter().filter(|r| !own.contains(&r.2)).map(|r| r.1).collect();
    // constraints, IK and pole targets are kept as words
    let (mut words, mut turned) = (HashSet::new(), HashSet::new());
    for w in s.objects.iter().flat_map(|o| o.cons.iter().chain(&o.rig)) {
        let turns = ["rotation=", "target_z="].iter().any(|k| w.contains(k));
        for k in ["target=", "pole="] {
            let Some((_, v)) = w.split_once(k) else { continue };
            let name = match v.strip_prefix('"') {
                Some(q) => q.split('"').next().unwrap_or(q),
                None => v.split([' ', ':']).next().unwrap_or(v),
            };
            if turns { turned.insert(name) } else { words.insert(name) };
        }
    }
    // the bones of a rig turn with it
    let (bones, plain): (Vec<_>, Vec<_>) =
        s.objects.iter().filter(|o| words.contains(o.name.as_str())).partition(|o| !o.rig.is_empty());
    all.extend(s.objects.iter().filter(|o| turned.contains(o.name.as_str())).chain(bones).map(|o| o.id));
    Held { all, place: plain.iter().map(|o| o.id).collect() }
}

/// Why the keys of `t` do nothing, or `None` when they do something.
fn why(s: &Scene, o: &Object, t: &Track, held: &dyn Fn(Id) -> [bool; 2]) -> Option<&'static str> {
    // whatever hangs on an object moves with it, or is looked at from it
    let carries = || s.has_phys() || held(o.id)[0] || (t.prop == Prop::Pos && held(o.id)[1]);
    let turn = matches!(t.prop, Prop::Rot | Prop::Quat);
    // a path sets place and turn from its first frame on
    let start = o.moves.iter().filter(|m| matches!(m.kind, MoveKind::Path | MoveKind::Drone) || m.kind.legs() && (m.by.is_some() || !m.via.is_empty())).map(|m| m.frames.map_or(s.timeline.start, |f| f[0].min(f[1]))).min();
    if (turn || t.prop == Prop::Pos) && start.is_some_and(|a| t.times.first().is_some_and(|f| *f >= a as f32)) {
        return Some("its `move` line sets place and turn; keep one of them");
    }
    if t.prop != Prop::Vis && o.phys.as_ref().is_some_and(|p| p.water.is_some()) && !held(o.id)[0] {
        return Some("a sea lies everywhere; its height is level=");
    }
    match &o.kind {
        ObjKind::Empty if !carries() => {
            Some(if held(o.id)[1] { "what follows it looks at its place only; key its pos" } else { "nothing hangs on it" })
        }
        ObjKind::Light(l) if t.prop == Prop::Pos && l.kind == LightKind::Sun && !carries() => {
            Some("a sun shines from everywhere alike; turn it")
        }
        ObjKind::Camera(c) if c.shot.is_some() && (turn || t.prop == Prop::Pos) => {
            Some("its shot finds the place; travel with `move {} dolly by=1`, or leave shot= away")
        }
        ObjKind::Mesh(_) | ObjKind::Light(_) if !o.visible && t.prop != Prop::Vis && !carries() && !shown(s, o.id) => {
            Some("it is hidden; write hide=false, or vis keys that show it")
        }
        _ if t.prop == Prop::Pos => None,
        ObjKind::Light(l) if t.prop.is_light() => wrong_lamp(l, t),
        ObjKind::Light(l) if turn && l.kind == LightKind::Point && !carries() => Some("a point light shines everywhere alike"),
        ObjKind::Light(l) if t.prop == Prop::Scale && l.kind != LightKind::Area && !carries() => {
            Some("only an area light has a size to scale")
        }
        _ if t.prop.is_light() => Some("it is not a light"),
        ObjKind::Camera(c) => match t.prop {
            Prop::Focus | Prop::Fstop if c.dof.is_none() && c.works_out().is_none() => Some("the camera has no blur; give it fstop="),
            Prop::Focus if c.dof.as_ref().is_some_and(|d| d.focus_obj.is_some()) => {
                Some("it focuses on an object; `cam {} focus=<m>` ends that")
            }
            Prop::Lens if c.proj == Proj::Ortho => Some("an orthographic camera has no focal length"),
            Prop::Lens if c.proj == Proj::Pano && c.dof.is_none() => Some("a panorama has no focal length"),
            Prop::Scale if !carries() => Some("a camera has no size"),
            Prop::Vis => Some("a camera is never seen; `shot` lines say which one films"),
            Prop::Morph => Some("it has no shapes"),
            _ => None,
        },
        _ if matches!(t.prop, Prop::Focus | Prop::Fstop | Prop::Lens | Prop::Shift) => Some("it is not a camera"),
        ObjKind::Mesh(m) if t.prop == Prop::Morph => (m.morph.is_empty() && s.mesh(m.mesh).is_none_or(|m| m.targets.is_empty()))
            .then_some("its mesh has no shapes (targets=)"),
        _ if t.prop == Prop::Morph => Some("it has no shapes"),
        ObjKind::Empty if t.prop == Prop::Vis && o.phys.as_ref().is_none_or(|p| p.liquid.is_none() && p.water.is_none()) => Some("an empty is never seen; hiding it does not hide what hangs on it"),
        _ => None,
    }
}

/// Keys show it at some time.
fn shown(s: &Scene, id: Id) -> bool {
    s.clips.iter().flat_map(|c| &c.tracks).any(|t| t.target == id && t.prop == Prop::Vis && t.values.iter().any(|v| *v > 0.0))
}

fn wrong_lamp(l: &Light, t: &Track) -> Option<&'static str> {
    let round = matches!(l.kind, LightKind::Point | LightKind::Spot);
    match t.prop {
        Prop::Radius if !round => Some("only point and spot lights have a radius"),
        Prop::Angle if l.kind != LightKind::Sun => Some("only a sun has an angle; a spot has cone="),
        Prop::Cone if l.kind != LightKind::Spot => Some("only a spot has a cone"),
        Prop::Size if l.kind != LightKind::Area => Some("only an area light has a size; a point or spot has radius="),
        _ => None,
    }
}

/// Whether a renderer shows anything of `t`.
pub fn works(s: &Scene, t: &Track) -> bool {
    s.object(t.target).is_some_and(|o| why(s, o, t, &|i| held(s).of(i)).is_none())
}

/// A thing whose mesh hangs on joints that have no file: they alone say where it is, so a place of its own does nothing.
fn stays(s: &Scene, k: &Skin) -> Vec<String> {
    let still = |o: &&Object| {
        let ObjKind::Mesh(m) = &o.kind else { return false };
        // a primitive has no joint numbers and stands at its own place, and so does what hangs on the thing
        let prim = s.mesh(m.mesh).is_some_and(|m| matches!(m.src, MeshSrc::Prim(_)));
        m.skin == Some(k.id) && o.xf.pos != [0.0; 3] && !prim && s.objects.iter().all(|c| c.parent != Some(o.id))
    };
    let said = |o: &Object| format!("{0}: the joints of skin {1} move it, so its pos does nothing; key what they hang on, or `obj {0} pos=0,0,0`", o.name, k.name);
    s.objects.iter().filter(|o| k.ibm == Ibm::Rest && still(o)).map(said).collect()
}

/// Keys (and lamp words) that change nothing, a sentence for each.
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("t");
/// let id = s.alloc_id();
/// let target = s.add_object(Object { kind: ObjKind::Camera(Camera::default()), ..Object::new(Id(0), "Cam") });
/// let key = |prop| Track { target, prop, interp: Interp::Linear, times: vec![0.0], values: vec![2.0] };
/// s.clips.push(Clip { id, name: "c".into(), src: None, bind: vec![], tracks: vec![key(Prop::Lens), key(Prop::Focus)], extras: Default::default() });
/// let n = keys::idle(&s);
/// assert!(n.len() == 1 && n[0].contains("fstop="), "{n:?}");
/// ```
pub fn idle(s: &Scene) -> Vec<String> {
    let mut out = vec![];
    let on = std::cell::OnceCell::new();
    let on = |i: Id| on.get_or_init(|| held(s)).of(i);
    for t in s.clips.iter().flat_map(|c| &c.tracks) {
        let Some(o) = s.object(t.target) else { continue };
        if let Some(w) = why(s, o, t, &on) {
            out.push(format!("{}: its {} keys do nothing: {}", o.name, t.prop.key(), w.replace("{}", &o.name)));
        }
        // 1 W/m2 is 683 lux: the numbers of `strength=` written as `power` are pitch dark
        let sun = matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun);
        if sun && t.prop == Prop::Power && t.values.iter().all(|v| *v < 100.0) && t.values.iter().any(|v| *v > 0.0) {
            out.push(format!("{0}: the power keys of a sun are lux, and these are dark; write {0}.strength for W/m2", o.name));
        }
    }
    for o in &s.objects {
        if let ObjKind::Camera(c) = &o.kind {
            let by_hand: Vec<&str> = [("pos", o.xf.pos), ("rot", o.xf.rot)].iter().filter(|x| x.1 != [0.0; 3]).map(|x| x.0).collect();
            if c.shot.is_some() && !by_hand.is_empty() {
                out.push(format!("{}: shot= finds the place, so {} does nothing; to place it by hand leave shot= away", o.name, by_hand.join("/")));
            }
            let focus = c.dof.as_ref().is_some_and(|d| d.focus > 0.0 || d.focus_obj.is_some());
            if focus && matches!(c.sharp, Some(crate::shot::Sharp::On(_))) {
                out.push(format!("{}: sharp= finds the focus, so focus= does nothing; keep one of them", o.name));
            }
        }
        if let ObjKind::Light(l) = &o.kind {
            let (d, area) = (Light::new(l.kind), l.kind == LightKind::Area);
            for (word, set, why) in [
                ("soft", !area && l.soft > 0.0, "it is for area lights; a spot has blend=, soft shadows are radius= or angle="),
                ("spread", !area && l.spread != d.spread, "it is for area lights; a spot has cone="),
                ("blend", l.kind != LightKind::Spot && l.blend != d.blend, "it is for spots; an area light has soft="),
                ("cone", l.kind != LightKind::Spot && l.cone != d.cone, "it is for spots; an area light has spread="),
            ] {
                if set {
                    out.push(format!("{}: {word}= does nothing: {why}", o.name));
                }
            }
        }
    }
    out.extend(s.skins.iter().flat_map(|k| stays(s, k)));
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, Extras, Interp};

    /// Nobody sees where a hidden thing goes, unless keys show it.
    #[test]
    fn a_hidden_thing_says_so() {
        let mut s = Scene::new("t");
        let lamp = ObjKind::Light(Light::new(LightKind::Area));
        let target = s.add_object(Object { visible: false, kind: lamp, ..Object::new(Id(0), "Lamp") });
        let id = s.alloc_id();
        let key = |prop, values| Track { target, prop, interp: Interp::Linear, times: vec![0.0], values };
        let tracks = vec![key(Prop::Pos, vec![0.0; 3])];
        s.clips.push(Clip { id, name: "c".into(), src: None, bind: vec![], tracks, extras: Extras::default() });
        assert!(idle(&s)[0].contains("hidden"), "{:?}", idle(&s));
        s.clips[0].tracks.push(key(Prop::Vis, vec![1.0]));
        assert!(idle(&s).is_empty(), "{:?}", idle(&s));
    }

    /// The place of a thing with a skin does nothing. That of its root does: it says where in the mesh the joints turn.
    #[test]
    fn a_figure_is_moved_by_its_joints() {
        let mut s = Scene::new("t");
        let rig = s.add_object(Object::new(Id(0), "Rig"));
        let hip = s.add_object(Object { parent: Some(rig), ..Object::new(Id(0), "Hip") });
        let (mesh, skin) = (s.alloc_id(), s.alloc_id());
        s.skins.push(Skin { id: skin, name: "Sk".into(), joints: vec![hip], root: Some(rig), ibm: Ibm::Rest });
        let kind = ObjKind::Mesh(crate::MeshInst { mesh, skin: Some(skin), morph: vec![], outline: None });
        s.add_object(Object { kind, ..Object::new(Id(0), "Body") });
        assert!(idle(&s).is_empty(), "{:?}", idle(&s));
        s.objects[0].xf.pos = [2.0, 0.0, 0.5];
        assert!(idle(&s).is_empty(), "{:?}", idle(&s));
        s.objects[2].xf.pos[0] = 1.0;
        let n = idle(&s);
        assert!(n.len() == 1 && n[0].contains("`obj Body pos=0,0,0`"), "{n:?}");
        // what hangs on it goes where it is
        let body = s.objects[2].id;
        s.add_object(Object { parent: Some(body), ..Object::new(Id(0), "Hat") });
        assert!(idle(&s).is_empty(), "{:?}", idle(&s));
    }

    /// An empty that a constraint, an IK chain or a camera follows has work to do.
    #[test]
    fn a_target_has_work_to_do() {
        let mut s = Scene::new("t");
        let t = s.add_object(Object::new(Id(0), "My Goal"));
        let other = s.add_object(Object::new(Id(0), "Box"));
        let id = s.alloc_id();
        let track = Track { target: t, prop: Prop::Pos, interp: Interp::Linear, times: vec![0.0], values: vec![0.0; 3] };
        s.clips.push(Clip { id, name: "c".into(), src: None, bind: vec![], tracks: vec![track], extras: Extras::default() });
        assert_eq!(idle(&s).len(), 1);
        for w in ["track_to target=\"My Goal\"", "a target=x pole=\"My Goal\" chain=2"] {
            s.objects.iter_mut().find(|o| o.id == other).unwrap().cons = vec![w.into()];
            assert!(idle(&s).is_empty(), "{w}: {:?}", idle(&s));
        }
        // it is looked at, not turned along
        s.clips[0].tracks[0].prop = Prop::Rot;
        assert!(idle(&s)[0].contains("key its pos"), "{:?}", idle(&s));
        s.objects.iter_mut().find(|o| o.id == other).unwrap().cons = vec!["a target=\"My Goal\" rotation=on".into()];
        assert!(idle(&s).is_empty(), "{:?}", idle(&s));
        s.clips[0].tracks[0].prop = Prop::Pos;
        s.objects.iter_mut().find(|o| o.id == other).unwrap().cons.clear();
        s.add_object(Object { kind: ObjKind::Camera(crate::Camera { sharp: Some(crate::shot::Sharp::On(t)), ..Default::default() }), ..Object::new(Id(0), "Cam") });
        assert!(idle(&s).is_empty());
    }
}
