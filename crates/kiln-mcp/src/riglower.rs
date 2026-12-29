//! Rigs for the native renderer and the oracles: [`kiln_io::rig`] with the animation of the oracles.
pub use kiln_io::rig::*;
use kiln_ir::{Prop, Scene};
use kiln_oracle::Anim;
use std::borrow::Cow;
use std::path::Path;

/// `s` at `frame` with its rigs evaluated; warnings for what could not be (named, not fatal).
pub fn lowered<'a>(s: &'a Scene, dir: &Path, anim: &Anim, frame: f32, cache: &mut RigCache) -> (Cow<'a, Scene>, Vec<String>) {
    if !has_rig(s) {
        return (Cow::Borrowed(s), vec![]);
    }
    let morph = |id| {
        let t = anim.tracks.get(&id)?.iter().find(|t| t.prop == Prop::Morph)?;
        Some(kiln_io::extras::sample(t, frame))
    };
    let at = Moving { worlds: anim.pose(s, frame), morph: &morph, keyed: &|id| anim.tracks.contains_key(&id) };
    kiln_io::rig::lowered(s, dir, &at, frame, cache)
}

/// Skinned meshes and things a bone holds, put at their place in the world at `frame` and taken off their parent. `low` is
/// `pre` posed for this one frame only: a figure that travels would slide as one stiff piece while the shutter is open, the
/// foot it stands on too. The figure keeps its keys, for the cameras and things that follow it. What stands on something
/// that moves, a rider on a board, goes on with that.
pub fn still(low: &mut Scene, pre: &Scene, anim: &Anim, frame: f32) {
    let goes = |t: &kiln_ir::Track| matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale);
    let keyed = |id| anim.tracks.get(&id).is_some_and(|t| t.iter().any(goes));
    let travels = |o: &kiln_ir::Object| std::iter::successors(Some(o), |o| o.parent.and_then(|p| pre.object(p))).any(|o| keyed(o.id));
    let parts: Vec<_> = pre.objects.iter().filter(|o| (o.armature.is_some() || o.parent_bone.is_some()) && travels(o)).map(|o| o.id).collect();
    if parts.is_empty() {
        return;
    }
    // `light only=Rig` and `world fog_over=Rig` mean all that hangs below: named one by one, before it hangs there no more
    let all = |of: &mut Vec<kiln_ir::Id>| of.extend(pre.below(of));
    all(&mut low.world.fog_over);
    for o in &mut low.objects {
        if let kiln_ir::ObjKind::Light(l) = &mut o.kind {
            all(&mut l.only);
        }
    }
    let worlds = anim.pose(low, frame);
    // the armature of a part, and what that stands on, if it moves
    let carrier = |id| {
        let o = pre.object(id)?;
        let arm = pre.object(o.parent.filter(|_| o.parent_bone.is_some()).or(o.armature)?)?;
        arm.parent.filter(|p| pre.object(*p).is_some_and(travels))
    };
    for id in parts {
        let (Some(w), Some(o)) = (worlds.get(&id), low.objects.iter_mut().find(|o| o.id == id)) else { continue };
        let on = carrier(id);
        let back = on.and_then(|p| kiln_ir::math::mat4_affine_inverse(worlds.get(&p)?));
        let (w, on) = back.map_or((*w, None), |b| (kiln_ir::math::mat4_mul(&b, w), on));
        let w = &w;
        let mut xf = transform_of(w);
        // a new size grows fur again: no noise in it from frame to frame
        xf.scale = xf.scale.map(|v| (v * 1e4).round() / 1e4);
        let off = xf.matrix().iter().flatten().zip(w.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        // sheared by its parents: no place of its own says that
        if off > 1e-3 * w.iter().flatten().fold(1.0, |m: f64, v| m.max(v.abs())) {
            continue;
        }
        (o.xf, o.parent, o.parent_bone) = (xf, on, None);
        for c in &mut low.clips {
            c.tracks.retain(|t| t.target != id || !goes(t));
        }
    }
}

/// A bone or a constraint leads `o`, or something that it hangs on.
fn led(s: &Scene, o: &kiln_ir::Object) -> bool {
    let by = |o: &kiln_ir::Object| o.parent_bone.is_some() || !o.cons.is_empty();
    std::iter::successors(Some(o), |o| o.parent.and_then(|p| s.object(p))).take(64).any(by)
}

/// Bones and places only: no skin is bent for this, and no mesh copied for every frame.
fn bare(s: &Scene) -> Scene {
    let mut bare = Scene { timeline: s.timeline.clone(), objects: s.objects.clone(), ..Scene::new(&s.name) };
    bare.objects.iter_mut().for_each(|o| o.armature = None);
    bare
}

/// What [`camera`] needs of `s`, when a bone or a constraint leads one of its cameras.
pub fn led_cameras(s: &Scene) -> Option<Scene> {
    s.objects.iter().any(|o| matches!(o.kind, kiln_ir::ObjKind::Camera(_)) && led(s, o)).then(|| bare(s))
}

/// The camera that is on at `frame`, and where it stands. `bare` is what [`led_cameras`] gave.
pub fn camera(bare: &Scene, dir: &Path, anim: &Anim, frame: i32) -> Option<(kiln_ir::Id, kiln_ir::math::Mat4)> {
    let cam = bare.active_camera(frame)?;
    let low = lowered(bare, dir, anim, frame as f32, &mut RigCache::default()).0;
    let at = anim.pose(&low, frame as f32);
    at.get(&cam).map(|m| (cam, *m))
}

/// Where everything that hangs on a bone or a constraint is on each frame of the timeline.
fn places(s: &Scene, anim: &Anim, dir: &Path) -> std::collections::HashMap<kiln_ir::Id, Vec<kiln_ir::math::Mat4>> {
    let mut all: std::collections::HashMap<_, _> = s.objects.iter().filter(|o| led(s, o)).map(|o| (o.id, vec![])).collect();
    if all.is_empty() {
        return all;
    }
    let bare = bare(s);
    let mut cache = RigCache::default();
    for f in s.timeline.start..=s.timeline.end.max(s.timeline.start) {
        let low = lowered(&bare, dir, anim, f as f32, &mut cache).0;
        let at = anim.pose(&low, f as f32);
        all.iter_mut().for_each(|(id, v): (_, &mut Vec<_>)| v.push(at.get(id).copied().unwrap_or(kiln_ir::math::IDENTITY)));
    }
    all
}

/// The liquids of a scene with rigs over the whole timeline. [`lowered`] poses it for one frame at a time, and in one frame
/// nothing pours.
pub fn poured(s: &Scene, anim: &Anim, dir: &Path) -> Result<Vec<kiln_io::liquid::Flow>, kiln_io::Error> {
    let wet = |o: &kiln_ir::Object| o.phys.as_ref().is_some_and(|p| p.liquid.is_some());
    if !s.objects.iter().any(wet) {
        return Ok(vec![]);
    }
    let mut assets = kiln_io::glb::Assets::new(dir);
    assets.places = std::sync::Arc::new(places(s, anim, dir));
    let mut s = s.clone();
    // smoke and particles have their turn with the picture
    for o in s.objects.iter_mut().filter(|o| !wet(o)) {
        if o.phys.as_mut().is_some_and(|p| { p.smoke = None; *p == Default::default() }) {
            o.phys = None;
        }
    }
    kiln_io::phys::lowered_all(&s, &mut assets)?;
    Ok(assets.liquid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cup that a bone tips over pours once, for all frames.
    #[test]
    fn a_led_cup_pours() {
        let s = kiln_lang::parse(
            "kiln 1\nscene s\ntimeline fps=24 frames=0..20\nobj Rig pos=0,0,1\nbone Rig.hand head=0,0,0 tail=0,0.1,0\nobj Cup parent=Rig bone=hand\n\
             geo Cup lathe path=\"0,0 0.03,0 0.03,0.05 0.027,0.05 0.027,0.004 0,0.004\" as=poly sides=16\n\
             liquid Milk in=Cup what=milk fill=0.5 drops=1000\n\
             pose Rig.hand frame=0 rot=0,0,0\npose Rig.hand frame=20 rot=170,0,0\n",
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("kiln-led-cup-{}", std::process::id()));
        let mut a = kiln_io::glb::Assets::new(&dir);
        let s = kiln_io::geo::lowered(&s, &mut a).0;
        assert!(has_rig(&s));
        let all = poured(&s, &Anim::load(&s, &mut a), &dir).unwrap();
        let least = |f: usize| all[0].frames.get(f).unwrap().pos.iter().map(|p| p[2]).fold(f32::MAX, f32::min);
        assert!(least(0) > 0.99 && least(20) < 0.9, "{} {}", least(0), least(20));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A camera that a constraint or a bone leads goes as long as that does.
    #[test]
    fn a_led_camera_goes_with_what_leads_it() {
        let goes = |cam: &str| -> Option<Vec<i32>> {
            let s = kiln_lang::parse(&format!(
                "kiln 1\nscene s\ntimeline fps=10 frames=0..10\nmesh m cube size=1\nobj Ball mesh=m pos=0,0,1\nobj Rig pos=0,0,1\n\
                 bone Rig.head head=0,0,0 tail=0,0,1\npose Rig.head frame=0 rot=0,0,0\npose Rig.head frame=5 rot=0,0,90\n\
                 obj Hat parent=Rig bone=head\n{cam}\nclip c\ntrack c Ball.pos linear 0:0,0,1 5:3,0,1\n"
            ))
            .unwrap();
            let anim = Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
            let bare = led_cameras(&s)?;
            let at = |f| camera(&bare, Path::new("."), &anim, f).unwrap();
            Some((0..10).filter(|f| at(*f) != at(f + 1)).collect())
        };
        let moves = Some(vec![0, 1, 2, 3, 4]);
        assert_eq!(goes("cam C pos=0,-5,1 rot=90,0,0\ncon C track_to target=Ball track=-z up=y"), moves);
        assert_eq!(goes("cam C parent=Hat pos=0,-5,0 rot=90,0,0"), moves);
        // the bone holds something else
        assert_eq!(goes("cam C pos=0,-5,1 rot=90,0,0"), None);
    }

    /// Keys of a target turn what follows it.
    #[test]
    fn a_keyed_target_turns_what_follows_it() {
        let s = kiln_lang::parse(
            "kiln 1\nscene s\ntimeline fps=10 frames=0..10\nmesh m cube size=1\nobj Goal pos=0,-2,0\nobj Arm mesh=m\n\
             con Arm track_to target=Goal\nclip c\ntrack c Goal.pos linear 0:0,-2,0 10:2,0,0\n",
        )
        .unwrap();
        assert!(kiln_ir::keys::idle(&s).is_empty());
        let mut assets = kiln_io::glb::Assets::new(".");
        let (anim, mut cache) = (Anim::load(&s, &mut assets), RigCache::default());
        let arm = s.objects.iter().find(|o| o.name == "Arm").unwrap().id;
        let [a, b] = [0.0, 10.0].map(|f| lowered(&s, Path::new("."), &anim, f, &mut cache).0.world_matrices()[&arm]);
        let far = a.iter().flatten().zip(b.iter().flatten()).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max);
        assert!(far > 0.5, "{a:?} {b:?}");
    }
}
