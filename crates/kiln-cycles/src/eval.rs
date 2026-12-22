//! Scene state at a frame: object transforms (clips applied, world matrices), morph weights, and
//! animated light / camera values. Blender semantics: channels are interpolated per component
//! (quaternions are normalised afterwards), evaluated at integer frames.
use kiln_io::extras::sample;
use kiln_io::glb::Assets;
use kiln_ir::math::{euler_to_quat, mat4_mul, quat_normalize, trs_to_mat4, Mat4, IDENTITY};
use kiln_ir::{Camera, Id, Light, LightKind, ObjKind, Prop, Scene, Track};
use std::collections::HashMap;

/// Translation, rotation (quaternion x, y, z, w), scale.
type Trs = ([f64; 3], [f64; 4], [f64; 3]);

/// Every track of every clip (asset clips loaded and converted to Z-up), and how many channels
/// were skipped because their target is missing.
pub fn load_tracks(s: &Scene, assets: &mut Assets) -> Result<(Vec<Track>, usize), String> {
    let mut out = Vec::new();
    let mut skipped = 0;
    for c in &s.clips {
        let (t, k) = kiln_io::load::clip_tracks(s, c, assets)
            .map_err(|e| format!("clip {}: {e}", c.name))?;
        out.extend(t);
        skipped += k;
    }
    Ok((out, skipped))
}

/// The scene at one frame.
#[derive(Clone, Debug, Default)]
pub struct Pose {
    pub local: HashMap<Id, Mat4>,
    pub world: HashMap<Id, Mat4>,
    pub morph: HashMap<Id, Vec<f32>>,
    pub lights: HashMap<Id, Light>,
    pub cams: HashMap<Id, Camera>,
    /// Objects a `vis` track hides at this frame.
    pub hidden: std::collections::HashSet<Id>,
}

/// Evaluate `tracks` on `s` at frame `f`.
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("s");
/// let id = s.add_object(Object::new(Id(0), "A"));
/// let t = Track { target: id, prop: Prop::Pos, interp: Interp::Linear, times: vec![0.0, 10.0],
///                 values: vec![0.0, 0.0, 0.0, 10.0, 0.0, 0.0] };
/// let p = kiln_cycles::eval::pose(&s, &[t], 5.0);
/// assert!((p.world[&id][0][3] - 5.0).abs() < 1e-6);
/// ```
pub fn pose(s: &Scene, tracks: &[Track], f: f32) -> Pose {
    let mut trs: HashMap<Id, Trs> = HashMap::new();
    let mut p = Pose::default();
    for o in &s.objects {
        let d = |v: [f32; 3]| [v[0] as f64, v[1] as f64, v[2] as f64];
        trs.insert(
            o.id,
            (d(o.xf.pos), euler_to_quat(d(o.xf.rot)), d(o.xf.scale)),
        );
        match &o.kind {
            ObjKind::Mesh(mi) if !mi.morph.is_empty() => {
                p.morph.insert(o.id, mi.morph.clone());
            }
            ObjKind::Light(l) => {
                p.lights.insert(o.id, l.clone());
            }
            ObjKind::Camera(c) => {
                p.cams.insert(o.id, c.clone());
            }
            _ => {}
        }
    }
    for t in tracks {
        if t.prop == Prop::Vis {
            if sample(t, f).first().is_some_and(|v| *v < 0.5) {
                p.hidden.insert(t.target);
            }
            continue;
        }
        let Some(e) = trs.get_mut(&t.target) else {
            continue;
        };
        let v = sample(t, f);
        let g = |i: usize| v.get(i).copied().unwrap_or(0.0) as f64;
        match t.prop {
            Prop::Pos => e.0 = [g(0), g(1), g(2)],
            Prop::Rot => e.1 = euler_to_quat([g(0), g(1), g(2)]),
            Prop::Quat => e.1 = quat_normalize([g(0), g(1), g(2), g(3)]),
            Prop::Scale => e.2 = [g(0), g(1), g(2)],
            Prop::Morph => {
                p.morph.insert(t.target, v.clone());
            }
            Prop::Focus | Prop::Fstop | Prop::Lens | Prop::Shift => {
                if let Some(c) = p.cams.get_mut(&t.target) {
                    match t.prop {
                        Prop::Lens => c.lens = v[0],
                        Prop::Shift => c.shift = [v[0], v[1]],
                        _ => {
                            if let Some(dof) = c.dof.as_mut() {
                                if t.prop == Prop::Focus {
                                    dof.focus = v[0];
                                } else {
                                    dof.fstop = v[0];
                                }
                            }
                        }
                    }
                }
            }
            Prop::Power => {
                if let Some(l) = p.lights.get_mut(&t.target) {
                    l.power = v[0];
                }
            }
            Prop::Color => {
                if let Some(l) = p.lights.get_mut(&t.target) {
                    l.color = [v[0], v[1], v[2]];
                }
            }
            Prop::Vis => {} // handled above
        }
    }
    for o in &s.objects {
        let (t, q, sc) = trs[&o.id];
        p.local.insert(o.id, trs_to_mat4(t, q, sc));
    }
    let parent: HashMap<Id, Option<Id>> = s.objects.iter().map(|o| (o.id, o.parent)).collect();
    for o in &s.objects {
        let mut chain = vec![o.id];
        let mut cur = o.parent;
        while let Some(pid) = cur {
            if chain.contains(&pid) || !parent.contains_key(&pid) {
                break;
            }
            chain.push(pid);
            cur = parent[&pid];
        }
        let mut m = IDENTITY;
        for id in chain.iter().rev() {
            m = mat4_mul(&m, &p.local[id]);
        }
        p.world.insert(o.id, m);
    }
    p
}

/// Sun power in the IR is lux; Cycles wants W/m² (Blender's sun strength).
///
/// ```
/// use kiln_ir::*;
/// let mut l = Light::new(LightKind::Sun);
/// l.power = 683.0;
/// assert!((kiln_cycles::eval::light_strength(&l) - 1.0).abs() < 1e-4);
/// ```
pub fn light_strength(l: &Light) -> f32 {
    if l.kind == LightKind::Sun {
        kiln_io::sun_w_m2(l.power) as f32
    } else {
        l.power
    }
}

/// Transform a point.
pub fn xform(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    let v = [p[0] as f64, p[1] as f64, p[2] as f64];
    let r = |i: usize| (m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3]) as f32;
    [r(0), r(1), r(2)]
}

/// Transform a direction (linear part only).
pub fn xdir(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    let v = [p[0] as f64, p[1] as f64, p[2] as f64];
    let r = |i: usize| (m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2]) as f32;
    [r(0), r(1), r(2)]
}
