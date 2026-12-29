//! The review a director gives every check render, so problems show up before the final:
//! colour per material as rendered, frame tone, AgX glow and tint, motion against natural
//! ranges, depth of field, sunlight and bloom, plus a count of open (`!`) items.
//!
//! Agent test v6 (K6 character r1): the "as rendered" list came only with the final render
//! (call 9). The agent inspected once and stopped, because any fix then cost a full re-render. The
//! judge's "arms barely swing", in its notes since v4, had no Kiln signal at all.
//! [`build`] runs on every Blender render (edit check=blender, render at any size) and [`text`]
//! turns it into reply lines. The final video keeps only the `!` lines.

use crate::look::{self, Probe};
use crate::project::Project;
use kiln_ir::math::Mat4;
use kiln_ir::{math, Id, LightKind, ObjKind, Prop, Scene};
use kiln_oracle::{Anim, CamView, Geo, Image, RayOpts};
use std::collections::HashMap;

/// A ready-to-apply edit line for an open item, appended to its `!` line. The reply digest
/// ([`crate::digest`]) takes the markers out, checks the lines apply, and gathers them into one
/// `fix:` block, so every open item is fixed in one `edit` call (agent test v7: 1-4 items were
/// still open at every final, and 35 `run` calls redid what the lines described).
///
/// ```
/// assert_eq!(kiln_mcp::review::fix("amp A x=2"), "⟨fix amp A x=2⟩");
/// ```
pub fn fix(edit: &str) -> String {
    format!("⟨fix {edit}⟩")
}

/// What a render's reply reviews: the frame, the meshes in view at it and the scene-level notes.
#[derive(Clone, Debug, Default)]
pub struct Review {
    pub frame: i32,
    pub probes: Vec<Probe>,
    /// `\n`-led lines from the scene alone (glow, motion, depth of field, sun, bloom).
    pub notes: String,
    /// Final video: keep only the `!` lines.
    pub fin: bool,
    /// Glass in view and the object seen through its middle, by name.
    pub glass: Vec<(String, String)>,
    /// A photo or a real sky lights the scene: the light's tint is the place's own.
    pub pictured: bool,
}

/// Review of `scene` at `frame`, from the project's geometry, camera and animation.
/// `stills`: the frames a reader sees (empty: start, middle and end).
pub(crate) fn build(
    pr: &mut Project,
    scene: &Scene,
    frame: i32,
    fin: bool,
    stills: &[i32],
) -> Review {
    let geo = pr.geo(scene, frame);
    let cam = pr.camera(scene, &geo, frame);
    let anim = pr.anim(scene);
    let probes = cam
        .as_ref()
        .map(|c| look::probes(scene, &geo, c))
        .unwrap_or_default();
    let mut notes = look::glow_note(scene);
    let now = crate::pattern::Now { low: scene, anim: &anim, geo: &geo, cam: cam.as_ref() };
    if let Some(t) = crate::meter::shown(scene, &geo, cam.as_ref().map(|c| c.id), &mut pr.cache_mut().assets) {
        notes += &crate::meter::faint(scene, &geo, &t, &crate::meter::read(&now, &t));
    }
    notes += &clip_lines(scene, &anim, Some(&geo), stills);
    if notes.contains("\nwalk: ") {
        notes += &contact_line(pr, scene);
    }
    let dir = pr.dir.clone();
    notes += &crate::swing::hidden_lines(scene, &anim, pr.cache_mut(), &dir, stills);
    // rig lines: limbs through the body, foot sliding, Euler flips
    notes += &crate::rigcheck::lines(scene, &anim, &dir, pr.rigs_mut());
    if let Some(c) = &cam {
        notes += &dof_line(scene, &geo, c);
        notes += &sun_lines(scene, &geo, c);
    }
    notes += &bloom_line(scene, &probes);
    let glass = cam
        .as_ref()
        .map(|c| glass_behind(scene, &geo, c))
        .unwrap_or_default();
    Review {
        frame,
        probes,
        notes,
        fin,
        glass,
        pictured: scene.world.pictured(),
    }
}

/// Reply lines of a review. `img` is the rendered frame (None: notes only).
///
/// ```
/// use kiln_mcp::review::{text, Review};
/// let i = kiln_mcp::backend::ramp(4, 3);
/// let r = Review { frame: 30, probes: vec![("Box".into(), None, vec![(0.5, 0.0), (0.5, 0.99)])],
///     notes: "\n! light K tint shows #aaaaaa".into(), ..Default::default() };
/// let t = text(Some(&i), &r);
/// assert!(t.starts_with("\nreview f30, as rendered (largest first):\n  Box: "), "{t}");
/// assert!(t.contains("\nframe luma p5/p50/p95 "), "{t}");
/// // the tint note and the grey test frame: two open items
/// assert!(t.ends_with("open: 2 ! items above; fix them before the final render"), "{t}");
/// let t = text(Some(&i), &Review { fin: true, ..r });
/// assert!(!t.contains("Box:") && t.contains("! before you finish: 2 open ! items"), "{t}");
/// ```
pub fn text(img: Option<&Image>, r: &Review) -> String {
    let mut rows = String::new();
    if let Some(im) = img {
        for (name, base, pts) in &r.probes {
            let c = look::mean_rgb(im, pts);
            let nm = c.map(look::color_name).unwrap_or_default();
            let row = format!("\n  {name}: {nm}, {}", look::color_part(*base, c));
            if !r.fin || row.contains(" ! ") {
                rows += &row;
            }
        }
    }
    let mut t = String::new();
    if !rows.is_empty() {
        t += &format!("\nreview f{}, as rendered (largest first):{rows}", r.frame);
    }
    if let Some(im) = img {
        t += &frame_tone(im, r.pictured);
        t += &glass_lines(im, r);
    }
    for l in r.notes.lines().filter(|l| !l.is_empty()) {
        if !r.fin || l.starts_with("! ") {
            t += "\n";
            t += l;
        }
    }
    let open = t.matches("! ").count();
    if r.fin {
        if open > 0 || img.is_some() {
            t += &format!("\n! before you finish: {open} open ! item{} above; hold each colour, size, motion and camera word of the brief against the stills", if open == 1 { "" } else { "s" });
        }
    } else if open > 0 {
        t += &format!(
            "\nopen: {open} ! item{} above; fix {} before the final render",
            if open == 1 { "" } else { "s" },
            if open == 1 { "it" } else { "them" }
        );
    }
    t
}

/// Luma percentiles and mean saturation of a frame, with `!` lines past the ranges agent tests
/// measured. Frames judged look >= 8 (v4-v6, all four videos) had mean saturation >= .30. Every
/// product frame judged look <= 6 had saturation <= .21 and a median luma of .65-.84 (high-key,
/// "window blown out, flat lighting"). `pictured`: a photo or a real sky is the light, there is
/// no lamp to tint.
///
/// ```
/// let grey = kiln_oracle::Image { w: 2, h: 1, rgba: vec![200, 200, 200, 255, 230, 230, 230, 255] };
/// let t = kiln_mcp::review::frame_tone(&grey, false);
/// assert!(t.contains("! frame is nearly grey") && t.contains("! high-key frame"), "{t}");
/// assert!(!kiln_mcp::review::frame_tone(&grey, true).contains("the key a temp="));
/// ```
pub fn frame_tone(im: &Image, pictured: bool) -> String {
    let n = (im.w * im.h) as usize;
    if im.rgba.len() < n * 4 {
        return String::new();
    }
    if n == 0 {
        return String::new();
    }
    let step = (n / 20000).max(1);
    let (mut ls, mut sat) = (vec![], 0.0);
    for i in (0..n).step_by(step) {
        let p = &im.rgba[i * 4..i * 4 + 3];
        let c = [
            p[0] as f64 / 255.0,
            p[1] as f64 / 255.0,
            p[2] as f64 / 255.0,
        ];
        ls.push(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]);
        sat += look::sat_val(c).0;
    }
    sat /= ls.len() as f64;
    ls.sort_by(|a, b| a.total_cmp(b));
    let q = |f: f64| ls[((ls.len() - 1) as f64 * f) as usize];
    let (p5, p50, p95) = (q(0.05), q(0.5), q(0.95));
    let f2 = |x: f64| format!("{x:.2}").trim_start_matches('0').to_string();
    let mut t = format!(
        "\nframe luma p5/p50/p95 {}/{}/{} sat {}",
        f2(p5),
        f2(p50),
        f2(p95),
        f2(sat)
    );
    if sat < 0.2 {
        let how = if pictured {
            "the light has the tint of the photo or the sky, so give floor and props a coloured base, or lift the whole picture: comp Lift hsv sat=1.3"
        } else {
            "colour comes from the big surfaces and the key light, so give walls, floor or ground a coloured base and the key a temp= tint"
        };
        t += &format!("\n! frame is nearly grey (mean sat {}; frames judged look 8+ had .30+): {how}", f2(sat));
    }
    if p50 > 0.75 {
        t += &format!("\n! high-key frame (median luma {}): bright walls and fill flatten it; darken the walls or world, or lower the fill, so one key light or the sun shapes it", f2(p50));
    }
    if p95 < 0.3 {
        t += &format!(
            "\n! no highlights (p95 luma {}): raise the key light or exposure",
            f2(p95)
        );
    }
    t
}

// ---------------------------------------------------------------- motion

/// Forward-back swing of each limb segment in a walk that reads on screen, degrees peak to peak,
/// measured as the segment's direction (joint to child joint) in the vertical plane of travel,
/// what a side view shows. Legs follow clinical gait data (Perry & Burnfield, "Gait Analysis",
/// 2010: hip about 40°, knee to 60°). Arms are set from agent tests, measured on the skinned
/// mesh in Blender: K's 39° upper arm and 38° forearm (no elbow bend) were judged "arms barely
/// swing" in v4-v6, while A''s 49° and 65° passed. Animated walks swing arms more than gait data
/// (Williams, "The Animator's Survival Kit"). Blender itself ships no walk norms.
const WALK: [(&str, &[&str], f64, f64); 4] = [
    (
        "upper arm",
        &["upper_arm", "upperarm", "uparm", "arm"],
        45.0,
        60.0,
    ),
    ("forearm", &["forearm", "lowerarm", "lower_arm"], 55.0, 75.0),
    (
        "thigh",
        &["thigh", "upleg", "upperleg", "upper_leg"],
        40.0,
        58.0,
    ),
    (
        "shin",
        &["shin", "calf", "lowerleg", "lower_leg", "knee"],
        55.0,
        78.0,
    ),
];

/// Walk hip (pelvis) bob, metres, peak to peak: about 5 cm in gait data.
const BOB: (f64, f64) = (0.03, 0.06);

/// Which [`WALK`] joint a bone name is (`None` for others).
///
/// ```
/// use kiln_mcp::review::joint;
/// assert_eq!(joint("upper_arm.L"), Some(0));
/// assert_eq!(joint("forearm.R"), Some(1));
/// assert_eq!(joint("LeftUpLeg"), Some(2));
/// assert_eq!(joint("shin.L"), Some(3));
/// assert_eq!(joint("Armature"), None);
/// assert_eq!(joint("hips"), None);
/// ```
pub fn joint(name: &str) -> Option<usize> {
    let n = name.to_lowercase();
    if n.contains("armature") || n.contains("hand") {
        return None;
    }
    let fore = n.contains("fore") || n.contains("lower");
    WALK.iter()
        .enumerate()
        .position(|(i, (_, keys, _, _))| keys.iter().any(|k| n.contains(k)) && !(i == 0 && fore))
}

/// Rotation part of a matrix with unit columns (scale removed).
pub(crate) fn rot(m: &Mat4) -> [[f64; 3]; 3] {
    let mut r = [[0.0; 3]; 3];
    for c in 0..3 {
        let l = (0..3)
            .map(|i| m[i][c] * m[i][c])
            .sum::<f64>()
            .sqrt()
            .max(1e-12);
        for i in 0..3 {
            r[i][c] = m[i][c] / l;
        }
    }
    r
}

/// `aᵀ b`: the rotation of `b` in the frame of `a`.
pub(crate) fn tmul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| a[k][i] * b[k][j]).sum();
        }
    }
    r
}

/// Angle in degrees between two rotations.
pub(crate) fn ang(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
    let tr: f64 = (0..3)
        .map(|i| (0..3).map(|k| a[k][i] * b[k][i]).sum::<f64>())
        .sum();
    ((tr - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees()
}

/// How one keyed object moves over the clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Moving {
    pub id: Id,
    pub name: String,
    /// Largest angle between any two sampled local rotations (relative to the parent), degrees.
    /// Walk joints ([`joint`]) use the swing of the bone axis (+Y, Blender's and glTF's bone
    /// direction) instead, so a twist about the bone does not count as a swing.
    pub swing: f64,
    /// Rotation path length, degrees: for a spin it is the total turn.
    pub turn: f64,
    /// Horizontal distance from first to last sample, metres (world).
    pub travel: f64,
    /// Vertical range around the straight first-to-last line, metres (world).
    pub bob: f64,
    /// Unit horizontal direction of travel (zero when it does not travel).
    pub dir: [f64; 2],
    /// World direction from the joint to its child joint per sample (the limb on screen), walk
    /// joints with a child only.
    pub axis: Vec<[f64; 3]>,
}

impl Moving {
    /// Swing of the limb in the vertical plane along `dir` (forward-back, what a side view
    /// shows), degrees; [`Moving::swing`] without limb samples.
    pub fn sagittal(&self, dir: [f64; 2]) -> f64 {
        if self.axis.is_empty() {
            return self.swing;
        }
        let mut a: Vec<f64> = self
            .axis
            .iter()
            .map(|v| (v[2]).atan2(v[0] * dir[0] + v[1] * dir[1]).to_degrees())
            .collect();
        for i in 1..a.len() {
            while a[i] - a[i - 1] > 180.0 {
                a[i] -= 360.0;
            }
            while a[i] - a[i - 1] < -180.0 {
                a[i] += 360.0;
            }
        }
        let (lo, hi) = a
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
        if a.is_empty() {
            0.0
        } else {
            hi - lo
        }
    }
}

/// Every keyed object's motion, sampled at up to 48 frames over the timeline.
///
/// ```
/// use kiln_mcp::{keys, text::tokens};
/// let mut s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=24 frames=0..20\nmesh m cube\nobj A mesh=m\n").unwrap();
/// for l in ["key A frame=0 rot=0,0,-15 pos=0,0,0", "key A frame=10 rot=0,0,15 pos=1,0,0.04", "key A frame=20 rot=0,0,-15 pos=2,0,0"] {
///     keys::apply(&mut s, &kiln_oracle::Anim::default(), &keys::parse(&tokens(l)[1..]).unwrap()).unwrap();
/// }
/// let a = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
/// let m = &kiln_mcp::review::moving(&s, &a)[0];
/// assert_eq!(m.name, "A");
/// assert!((m.swing - 30.0).abs() < 0.5 && (m.travel - 2.0).abs() < 1e-3, "{m:?}");
/// assert!((m.bob - 0.04).abs() < 0.005, "{m:?}");
/// ```
pub fn moving(s: &Scene, anim: &Anim) -> Vec<Moving> {
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start + 1));
    let n = ((b - a) as usize + 1).clamp(2, 48);
    let frames: Vec<f32> = (0..n)
        .map(|i| a as f32 + (b - a) as f32 * i as f32 / (n - 1) as f32)
        .collect();
    let poses: Vec<HashMap<Id, Mat4>> = frames.iter().map(|f| anim.pose(s, *f)).collect();
    let mut ids: Vec<Id> = anim.tracks.keys().copied().collect();
    ids.sort();
    let mut out = vec![];
    for id in ids {
        let Some(o) = s.object(id) else { continue };
        let rs: Vec<[[f64; 3]; 3]> = poses
            .iter()
            .filter_map(|p| {
                let w = rot(p.get(&id)?);
                Some(match o.parent.and_then(|q| p.get(&q)) {
                    Some(pm) => tmul(&rot(pm), &w),
                    None => w,
                })
            })
            .collect();
        let ps: Vec<[f64; 3]> = poses
            .iter()
            .filter_map(|p| p.get(&id).map(|m| [m[0][3], m[1][3], m[2][3]]))
            .collect();
        if rs.len() < 2 || ps.len() < 2 {
            continue;
        }
        let mut swing: f64 = 0.0;
        let bone = joint(&o.name).is_some();
        for i in 0..rs.len() {
            for j in i + 1..rs.len() {
                let a = if bone {
                    let d: f64 = (0..3).map(|k| rs[i][k][1] * rs[j][k][1]).sum();
                    d.clamp(-1.0, 1.0).acos().to_degrees()
                } else {
                    ang(&rs[i], &rs[j])
                };
                swing = swing.max(a);
            }
        }
        let turn = rs.windows(2).map(|w| ang(&w[0], &w[1])).sum();
        let (p0, p1) = (ps[0], ps[ps.len() - 1]);
        let travel = ((p1[0] - p0[0]).powi(2) + (p1[1] - p0[1]).powi(2)).sqrt();
        let k = (ps.len() - 1) as f64;
        let dz: Vec<f64> = ps
            .iter()
            .enumerate()
            .map(|(i, p)| p[2] - (p0[2] + (p1[2] - p0[2]) * i as f64 / k))
            .collect();
        let bob = dz.iter().cloned().fold(f64::MIN, f64::max)
            - dz.iter().cloned().fold(f64::MAX, f64::min);
        let dir = if travel > 1e-6 {
            [(p1[0] - p0[0]) / travel, (p1[1] - p0[1]) / travel]
        } else {
            [0.0, 0.0]
        };
        let child = s
            .objects
            .iter()
            .find(|c| c.parent == Some(id))
            .map(|c| c.id);
        let axis = match child.filter(|_| bone) {
            Some(c) => poses
                .iter()
                .filter_map(|p| {
                    let (a, b) = (p.get(&id)?, p.get(&c)?);
                    let v = [b[0][3] - a[0][3], b[1][3] - a[1][3], b[2][3] - a[2][3]];
                    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    (l > 1e-6).then(|| [v[0] / l, v[1] / l, v[2] / l])
                })
                .collect(),
            None => vec![],
        };
        out.push(Moving {
            id,
            name: o.name.clone(),
            swing,
            turn,
            travel,
            bob,
            dir,
            axis,
        });
    }
    out
}

/// Motion review: what each keyed object does over the clip and, when something walks (a keyed
/// object travels 0.5 m+ while thigh or shin bones swing), each walk joint against [`WALK`] with
/// the `amp` line that brings it into range. With `geo`, a walker followed by the camera over a
/// bare ground also gets a `!` line: frames a cycle apart look the same, so the judge sees no
/// progress (K6 character: "frames 0 and 30 match", "featureless ground hides travel").
///
/// ```
/// use kiln_mcp::{keys, text::tokens};
/// let mut s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=30 frames=0..30\nmesh m cube\nobj Body mesh=m pos=0,0,1\nobj thigh.L mesh=m parent=Body\nobj upper_arm.L mesh=m parent=Body\n").unwrap();
/// for l in ["key Body frame=0 pos=0,0,1", "key Body frame=30 pos=1.5,0,1",
///     "key thigh.L frame=0 rot=-20,0,0", "key thigh.L frame=15 rot=20,0,0", "key thigh.L frame=30 rot=-20,0,0",
///     "key upper_arm.L frame=0 rot=4,0,0", "key upper_arm.L frame=15 rot=-4,0,0", "key upper_arm.L frame=30 rot=4,0,0"] {
///     keys::apply(&mut s, &kiln_oracle::Anim::default(), &keys::parse(&tokens(l)[1..]).unwrap()).unwrap();
/// }
/// let a = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
/// let t = kiln_mcp::review::motion_lines(&s, &a, None);
/// assert!(t.contains("walk: Body 1.5 m in 1 s"), "{t}");
/// assert!(t.contains("! upper_arm.L swings 8° forward-back (8° on its own); a walk that reads swings the upper arm 45-60°⟨fix amp upper_arm.L x=6⟩"), "{t}");
/// assert!(t.contains("! Body bobs 0 cm; a walk bobs the hips 3-6 cm"), "{t}");
/// assert!(!t.contains("! thigh.L"), "{t}");
/// ```
pub fn motion_lines(s: &Scene, anim: &Anim, geo: Option<&Geo>) -> String {
    let mv = moving(s, anim);
    if mv.is_empty() {
        return String::new();
    }
    let num = |x: f64, d: usize| kiln_oracle::report::num(x, d);
    let secs = (s.timeline.end - s.timeline.start).max(1) as f64 / s.timeline.fps.max(1.0) as f64;
    let mut big: Vec<&Moving> = mv.iter().collect();
    big.sort_by(|a, b| b.swing.total_cmp(&a.swing));
    let mut t = format!("\nmotion f{}..{}:", s.timeline.start, s.timeline.end);
    let depth = |id: Id| {
        let mut d = 0;
        let mut p = s.object(id).and_then(|o| o.parent);
        while let Some(q) = p {
            d += 1;
            p = s.object(q).and_then(|o| o.parent);
        }
        d
    };
    let root = |m: &Moving| s.object(m.id).is_some_and(|o| o.parent.is_none());
    for m in big.iter().take(8) {
        t += &format!(" {}", m.name);
        if m.travel >= 0.05 && root(m) {
            t += &format!(" travels {} m", num(m.travel, 2));
        }
        if m.swing >= 170.0 {
            t += &format!(" turns {}°", num(m.turn, 0));
        } else if m.swing >= 0.5 {
            t += &format!(" swings {}°", num(m.swing, 0));
        }
        // the angle is relative to the parent: say so when an ancestor turns too (a wheel on a
        // turning arm read as the sum of both)
        if m.swing >= 0.5 && joint(&m.name).is_none() {
            let mut p = s.object(m.id).and_then(|o| o.parent);
            while let Some(q) = p {
                if let Some(a) = mv.iter().find(|a| a.id == q && a.swing >= 0.5) {
                    t += &format!(" on top of {}'s turn", a.name);
                    break;
                }
                p = s.object(q).and_then(|o| o.parent);
            }
        }
        t += ",";
    }
    t.pop();
    let walker = mv
        .iter()
        // what a sea carries goes without walking
        .filter(|m| m.travel >= 0.5 && s.floats_on(m.id).is_none())
        .filter(|m| {
            s.object(m.id)
                .is_some_and(|o| !matches!(o.kind, ObjKind::Light(_) | ObjKind::Camera(_)))
        })
        .min_by_key(|m| depth(m.id));
    let legs = mv
        .iter()
        .any(|m| matches!(joint(&m.name), Some(2 | 3)) && m.swing >= 15.0);
    let Some(w) = walker.filter(|_| legs) else {
        return t;
    };
    t += &format!(
        "\nwalk: {} {} m in {} s ({} m/s)",
        w.name,
        num(w.travel, 2),
        num(secs, 1),
        num(w.travel / secs, 2)
    );
    for m in &mv {
        let Some(j) = joint(&m.name) else { continue };
        let (what, _, lo, hi) = WALK[j];
        // forward-back swing along the walk: what a side view shows (sideways swing hides)
        let sw = m.sagittal(w.dir);
        let x = (lo + hi) / 2.0 / sw.max(1.0);
        if sw < 0.9 * lo || sw > 1.3 * hi {
            // a joint keyed but never bent only follows its parent: amp has nothing to scale
            let fix = if m.swing < 2.0 && sw < lo {
                format!(": it never bends on its own: key {} rot= a 15-25° bend at the back of each swing, or amp its parent", m.name)
            } else {
                fix(&format!("amp {} x={}", m.name, num(x.min(6.0), 1)))
            };
            t += &format!(
                "\n! {} swings {}° forward-back ({}° on its own); a walk that reads swings the {what} {lo}-{hi}°{fix}",
                m.name,
                num(sw, 0),
                num(m.swing, 0)
            );
        }
    }
    let hips = mv
        .iter()
        .find(|m| {
            let n = m.name.to_lowercase();
            n.contains("hip") || n.contains("pelvis")
        })
        .unwrap_or(w);
    if hips.bob < 0.8 * BOB.0 {
        let fix = if hips.bob >= 0.002 {
            fix(&format!(
                "amp {} x={} pos=true",
                hips.name,
                num((0.045 / hips.bob).min(6.0), 1)
            ))
        } else {
            format!(": key {} pos= up 3 cm at each passing pose", hips.name)
        };
        t += &format!(
            "\n! {} bobs {} cm; a walk bobs the hips 3-6 cm{fix}",
            hips.name,
            num(hips.bob * 100.0, 1)
        );
    }
    if let Some(g) = geo {
        t += &travel_line(s, &mv, w, g);
    }
    t
}

/// `!` when the camera follows the walker and few objects stand near its path: the walk then
/// shows no progress on screen.
fn travel_line(s: &Scene, mv: &[Moving], w: &Moving, geo: &Geo) -> String {
    let cam = s
        .objects
        .iter()
        .find(|o| matches!(o.kind, ObjKind::Camera(_)))
        .map(|o| o.id);
    let tracked = cam.is_some_and(|c| {
        mv.iter().any(|m| m.id == c && m.travel >= 0.6 * w.travel)
            || s.object(c)
                .and_then(|o| o.parent)
                .is_some_and(|p| mv.iter().any(|m| m.id == p && m.travel >= 0.6 * w.travel))
    });
    if !tracked {
        return String::new();
    }
    let keyed: Vec<Id> = mv.iter().map(|m| m.id).collect();
    let Some(wi) = geo.inst(w.id) else {
        return String::new();
    };
    let wb = &geo.insts[wi].bb;
    let near = geo
        .insts
        .iter()
        .filter(|k| !keyed.contains(&k.id) && k.id != w.id)
        .filter(|k| {
            let b = &k.bb;
            let flat =
                b.max[2] - b.min[2] < 0.1 && (b.max[0] - b.min[0]).max(b.max[1] - b.min[1]) > 3.0;
            !flat
                && b.min[2] < wb.max[2]
                && b.max[0] > wb.min[0] - 2.0 - w.travel as f32
                && b.min[0] < wb.max[0] + 2.0 + w.travel as f32
        })
        .count();
    if near >= 2 {
        return String::new();
    }
    format!("\n! the camera follows {} and {near} object(s) stand near its path: on a plain ground frames a stride apart look alike, so the walk shows no progress; add props along the path or texture the ground", w.name)
}

/// Glass objects in view (a material with transmission >= 0.5) and the first opaque object the
/// camera sees through the middle of each, by name.
fn glass_behind(s: &Scene, geo: &Geo, cam: &CamView) -> Vec<(String, String)> {
    let o = [cam.m[0][3] as f32, cam.m[1][3] as f32, cam.m[2][3] as f32];
    let mut out = vec![];
    for (i, k) in geo.insts.iter().enumerate() {
        let glass = s.object(k.id).is_some_and(|ob| {
            s.obj_mats(ob)
                .iter()
                .filter_map(|m| s.material(*m))
                .any(|m| m.transmission >= 0.5)
        });
        if !glass {
            continue;
        }
        let c: Vec<f32> = (0..3)
            .map(|a| (k.bb.min[a] + k.bb.max[a]) / 2.0 - o[a])
            .collect();
        let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        if l < 1e-4 {
            continue;
        }
        let d = [c[0] / l, c[1] / l, c[2] / l];
        let (mut p, mut through) = (o, false);
        for _ in 0..16 {
            let Some((j, t)) = geo.ray(p, d, f32::MAX, RayOpts::SEEN) else {
                break;
            };
            if j == i {
                through = true;
            } else if !geo.insts[j].clear.iter().any(|x| *x) {
                if through {
                    out.push((k.name.clone(), geo.insts[j].name.clone()));
                }
                break;
            }
            let t = t + 2e-4;
            p = [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t];
        }
    }
    out
}

/// `!` for glass that does not read clear. Clear glass shows what is behind it: a tumbler's 4
/// surfaces lose about 4% each (Fresnel at IOR 1.45), so it should render at least 0.8 of the
/// luma behind it. On a dark surface it reads dark, and darker than its background it reads
/// smoked or chrome (K6 product r2: glass .50 against a .75 wall, "glass looks chrome, not
/// clear"). Product shots put a bright card or a back/rim light behind glass.
fn glass_lines(im: &Image, r: &Review) -> String {
    let probe = |n: &str| {
        let pre = format!("{n}/");
        r.probes
            .iter()
            .find(|p| p.0 == n || p.0.starts_with(&pre))
            .and_then(|p| look::mean_rgb(im, &p.2))
    };
    let luma = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let num = |x: f64| kiln_oracle::report::num(x, 2);
    let mut t = String::new();
    for (g, b) in &r.glass {
        let Some(cb) = probe(b) else { continue };
        let lb = luma(cb);
        if lb < 0.3 {
            t += &format!(
                "\n! {g} is clear glass seen against {b}, which renders {} (luma {}): glass shows what is behind it, so it reads dark and mirror-like; brighten {b} behind it or put a light behind {g} (back or rim light, a bright card)",
                look::color_name(cb),
                num(lb)
            );
        } else if let Some(cg) = probe(g).filter(|c| luma(*c) < 0.8 * lb) {
            t += &format!(
                "\n! {g} renders {} (luma {}), darker than {b} behind it (luma {}): clear glass passes about 85% of what is behind it, so it reads smoked or chrome; it mirrors and refracts darker surroundings: put a rim or back light on {g}, or brighten what is around it",
                look::color_name(cg),
                num(luma(cg)),
                num(lb)
            );
        }
    }
    t
}

// ---------------------------------------------------------------- stills and camera moves

/// Frames a reader of the stills sees: `stills`, else the timeline's start, middle and end (the
/// agent test judges f0, f30 and f59 of 0..59).
pub(crate) fn still_frames(s: &Scene, stills: &[i32]) -> Vec<i32> {
    if stills.len() >= 2 {
        return stills.to_vec();
    }
    let (a, b) = (s.timeline.start, s.timeline.end);
    let mut v = vec![a, (a + b + 1) / 2, b];
    v.dedup();
    v
}

/// Gap between two turn angles modulo a half turn, degrees in 0..=90: a flat or symmetric shape
/// half a turn on looks the same.
fn half_turn_gap(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(180.0);
    d.min(180.0 - d)
}

/// Local `pos` and `rot` (degrees, Blender XYZ Euler) of `id` at `frame`, as a `key` line takes
/// them.
fn chan(s: &Scene, anim: &Anim, id: Id, frame: f32) -> ([f64; 3], [f64; 3]) {
    let f = |v: &[f32]| [v[0] as f64, v[1] as f64, v[2] as f64];
    let o = s.object(id);
    let mut p = o.map(|o| f(&o.xf.pos)).unwrap_or_default();
    let mut r = o.map(|o| f(&o.xf.rot)).unwrap_or_default();
    for tr in anim.tracks.get(&id).into_iter().flatten() {
        let v = kiln_io::extras::sample(tr, frame);
        match tr.prop {
            Prop::Pos if v.len() >= 3 => p = f(&v),
            Prop::Rot if v.len() >= 3 => r = f(&v),
            Prop::Quat if v.len() >= 4 => {
                r = math::quat_to_euler([v[0] as f64, v[1] as f64, v[2] as f64, v[3] as f64])
            }
            _ => {}
        }
    }
    (p, r.map(f64::to_degrees))
}

/// `note:` lines for motion the stills cannot show. A keyed part that moves over the clip but
/// sits in (nearly) the same pose at every still reads as parked (K6 toon: the wave repeats
/// every 20 f, so f0, f30 and f59 all catch the arm at 145°). A spin whose stills fall half
/// turns apart reads as no turn (K6 motion: 360° in 60 f shows 0°, 180°, 354°). Notes, not `!`
/// items, and no fix: a key or `amp` that moves a still changes the cycle count, the turn or the
/// end pose the brief asked for, and K8 agents left every such fix open at the final.
///
/// ```
/// use kiln_mcp::{keys, text::tokens};
/// let mut s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=30 frames=0..60\nmesh m cube\nobj Arm mesh=m\nobj Coin mesh=m\n").unwrap();
/// for l in ["key Arm frame=0 rot=0,0,0", "key Arm frame=15 rot=40,0,0", "key Arm frame=30 rot=0,0,0",
///     "key Arm frame=45 rot=40,0,0", "key Arm frame=60 rot=0,0,0",
///     "key Coin frame=0 rot=0,0,0", "key Coin frame=60 rot=0,0,360"] {
///     keys::apply(&mut s, &kiln_oracle::Anim::default(), &keys::parse(&tokens(l)[1..]).unwrap()).unwrap();
/// }
/// let a = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
/// let t = kiln_mcp::review::stills_lines(&s, &a, &[]);
/// assert!(t.contains("note: Arm swings 40° over the clip but 0° across the stills f0,f30,f60: its cycle repeats"), "{t}");
/// assert!(t.contains("note: the stills f0,f30,f60 catch Coin 360° (at 0/180/360°) half turns apart"), "{t}");
/// assert!(!t.contains("! ") && !t.contains("⟨fix"), "{t}");
/// // stills that catch the swing: nothing to say
/// assert!(!kiln_mcp::review::stills_lines(&s, &a, &[0, 15]).contains("Arm"));
/// ```
pub fn stills_lines(s: &Scene, anim: &Anim, stills: &[i32]) -> String {
    let st = still_frames(s, stills);
    if st.len() < 2 {
        return String::new();
    }
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start + 1));
    let step = ((b - a) / 60).max(1) as usize;
    let mut fr: Vec<i32> = (a..=b).step_by(step).chain(st.iter().copied()).collect();
    fr.sort();
    fr.dedup();
    let poses: Vec<HashMap<Id, Mat4>> = fr.iter().map(|f| anim.pose(s, *f as f32)).collect();
    let si: Vec<usize> = st
        .iter()
        .filter_map(|f| fr.iter().position(|g| g == f))
        .collect();
    let fs = st
        .iter()
        .map(|f| format!("f{f}"))
        .collect::<Vec<_>>()
        .join(",");
    let num = |x: f64, d: usize| kiln_oracle::report::num(x, d);
    let dist = |p: &[f64; 3], q: &[f64; 3]| {
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
    };
    // largest gap over all samples and over the stills only
    let spans = |d: &dyn Fn(usize, usize) -> f64| {
        let (mut all, mut at): (f64, f64) = (0.0, 0.0);
        for i in 0..fr.len() {
            for j in i + 1..fr.len() {
                all = all.max(d(i, j));
            }
        }
        for (x, &i) in si.iter().enumerate() {
            for &j in &si[x + 1..] {
                at = at.max(d(i, j));
            }
        }
        (all, at)
    };
    let mut ids: Vec<Id> = anim.tracks.keys().copied().collect();
    ids.sort();
    let (mut parked, mut spins) = (vec![], vec![]);
    for id in ids {
        let Some(o) = s.object(id) else { continue };
        // the way of what lies on a sea is no cycle of keys
        if matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_)) || s.floats_on(id).is_some_and(|f| f.1 == id) {
            continue;
        }
        let rs: Vec<[[f64; 3]; 3]> = poses
            .iter()
            .filter_map(|p| {
                let w = rot(p.get(&id)?);
                Some(match o.parent.and_then(|q| p.get(&q)) {
                    Some(pm) => tmul(&rot(pm), &w),
                    None => w,
                })
            })
            .collect();
        if rs.len() != fr.len() {
            continue;
        }
        let ra = |i: usize, j: usize| ang(&rs[i], &rs[j]);
        let (swing, spread) = spans(&ra);
        if swing >= 170.0 {
            let mut cum = vec![0.0];
            for w in rs.windows(2) {
                cum.push(cum[cum.len() - 1] + ang(&w[0], &w[1]));
            }
            let turn = cum[cum.len() - 1];
            let th: Vec<f64> = si.iter().map(|&i| cum[i]).collect();
            let mut gap = f64::MAX;
            for i in 0..th.len() {
                for j in i + 1..th.len() {
                    gap = gap.min(half_turn_gap(th[i], th[j]));
                }
            }
            if gap >= 25.0 {
                continue;
            }
            let at: Vec<String> = th.iter().map(|x| num(x - th[0], 0)).collect();
            spins.push(format!(
                "{} {}° (at {}°)",
                o.name,
                num(turn, 0),
                at.join("/")
            ));
            continue;
        }
        if swing >= 20.0 && spread < 0.35 * swing {
            parked.push((
                o.name.clone(),
                format!("swings {}°", num(swing, 0)),
                format!("{}°", num(spread, 0)),
            ));
            continue;
        }
        let ps: Vec<[f64; 3]> = fr.iter().map(|f| chan(s, anim, id, *f as f32).0).collect();
        let pd = |i: usize, j: usize| dist(&ps[i], &ps[j]);
        let (range, pspread) = spans(&pd);
        if range >= 0.05 && pspread < 0.35 * range {
            parked.push((
                o.name.clone(),
                format!("moves {} cm", num(range * 100.0, 0)),
                format!("{} cm", num(pspread * 100.0, 0)),
            ));
        }
    }
    // notes, not `!` items: every still-side fix changes the brief's motion (K8: a key at f30
    // broke "two full strides", amp broke "one full turn" and left cards not facing the viewer;
    // agents kept the brief at all 8 finals)
    let why = "its cycle repeats between them, so only the video shows it; another cycle count would change that";
    let mut t = String::new();
    if parked.len() <= 3 {
        for (n, what, at) in &parked {
            t +=
                &format!("\nnote: {n} {what} over the clip but {at} across the stills {fs}: {why}");
        }
    } else {
        let top: Vec<String> = parked
            .iter()
            .take(4)
            .map(|p| format!("{} {}", p.0, p.1))
            .collect();
        t += &format!(
            "\nnote: {} keyed parts sit in the same pose at the stills {fs} though they move ({}): {why}",
            parked.len(),
            top.join(", "),
        );
    }
    if !spins.is_empty() {
        t += &format!(
            "\nnote: the stills {fs} catch {} half turns apart: a flat or symmetric shape looks the same in each, so only the video shows the turn",
            spins.join(", ")
        );
    }
    t
}

/// `!` when the camera moves toward what it looks at but the subject barely grows (K6 motion:
/// 0.8 m of about 9 m, 1.09x: "the push-in is slight"; K6 product: 1.14x, no note). Flags under
/// 1.12x; the line gives the end key for 1.3x.
fn push_line(s: &Scene, anim: &Anim, geo: &Geo) -> String {
    let Some(c) = s
        .objects
        .iter()
        .find(|o| matches!(o.kind, ObjKind::Camera(_)))
    else {
        return String::new();
    };
    let (a, b) = (s.timeline.start, s.timeline.end);
    let (Some(m0), Some(m1)) = (
        anim.pose(s, a as f32).get(&c.id).copied(),
        anim.pose(s, b as f32).get(&c.id).copied(),
    ) else {
        return String::new();
    };
    let p = |m: &Mat4| [m[0][3], m[1][3], m[2][3]];
    let (p0, p1) = (p(&m0), p(&m1));
    let r = rot(&m0);
    let fwd = [-r[0][2], -r[1][2], -r[2][2]];
    let mv = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let len = (mv[0] * mv[0] + mv[1] * mv[1] + mv[2] * mv[2]).sqrt();
    let along = mv[0] * fwd[0] + mv[1] * fwd[1] + mv[2] * fwd[2];
    if len < 0.05 || along < 0.7 * len {
        return String::new();
    }
    let f32v = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32];
    let Some((_, hit)) = geo.ray(f32v(p0), f32v(fwd), f32::MAX, RayOpts::SEEN) else {
        return String::new();
    };
    let d0 = hit as f64;
    let d1 = d0 - along;
    if d1 <= 0.1 || d0 / d1 >= 1.12 {
        return String::new();
    }
    let num = |x: f64, d: usize| kiln_oracle::report::num(x, d);
    let k = d0 * (1.0 - 1.0 / 1.3);
    let fx = if c.parent.is_none() {
        fix(&format!(
            "key {} frame={b} pos={},{},{}",
            c.name,
            num(p0[0] + fwd[0] * k, 2),
            num(p0[1] + fwd[1] * k, 2),
            num(p0[2] + fwd[2] * k, 2)
        ))
    } else {
        format!(": end it {} m nearer", num(k, 2))
    };
    format!(
        "\n! {} pushes in {} m of {} m: the subject grows {}x by f{b}; a push-in that reads grows it 1.2x or more{fx}",
        c.name,
        num(along, 2),
        num(d0, 1),
        num(d0 / d1, 2)
    )
}

/// The whole motion review: [`motion_lines`], [`stills_lines`] and, with `geo`, a camera
/// push-in too slight to read.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube\nobj A mesh=m\n").unwrap();
/// assert_eq!(kiln_mcp::review::clip_lines(&s, &kiln_oracle::Anim::default(), None, &[]), "");
/// ```
pub fn clip_lines(s: &Scene, anim: &Anim, geo: Option<&Geo>, stills: &[i32]) -> String {
    let mut t = motion_lines(s, anim, geo);
    t += &morph_lines(s, anim, stills);
    t += &stills_lines(s, anim, stills);
    if let Some(g) = geo {
        t += &push_line(s, anim, g);
    }
    t
}

/// Keyed morph weights (shape keys: mouth, blinks) over the clip: each target's range and the
/// frames it is over 0.5, with `!` when a target that goes over 0.5 is under it at every still
/// (the stills never show it). Agent test v6/v7 character: "mouth/blinks can't be confirmed";
/// both v7 runs read shape-key values per frame with bpy.
///
/// ```
/// use kiln_ir::*;
/// let mut s = kiln_lang::parse("kiln 1\nscene s\ntimeline fps=30 frames=0..59\nmesh m cube\nobj Head mesh=m\n").unwrap();
/// s.meshes[0].targets = vec!["mouth".into(), "blink".into()];
/// let id = s.objects[0].id;
/// let mut a = kiln_oracle::Anim::default();
/// a.tracks.insert(id, vec![Track { target: id, prop: Prop::Morph, interp: Interp::Linear,
///     times: vec![0.0, 20.0, 22.0, 24.0, 59.0], values: vec![0.5, 0.0, 0.2, 1.0, 0.8, 0.0, 0.4, 0.0, 0.5, 0.0] }]);
/// let t = kiln_mcp::review::morph_lines(&s, &a, &[0, 30, 59]);
/// // per key: mouth, blink (f0 .5/0, f20 .2/1, f22 .8/0, f24 .4/0, f59 .5/0)
/// assert!(t.starts_with("\nmorph Head: mouth 0.2..0.8 over 0.5 f22-23; blink 0..1 over 0.5 f11-20"), "{t}");
/// assert!(t.contains("! Head blink goes to 1 (f11-20) but is under 0.5 at every still f0,f30,f59"), "{t}");
/// // a still inside the blink: nothing to say about it
/// assert!(!kiln_mcp::review::morph_lines(&s, &a, &[0, 15, 59]).contains("! Head blink"));
/// ```
pub fn morph_lines(s: &Scene, anim: &Anim, stills: &[i32]) -> String {
    let (a, b) = (s.timeline.start, s.timeline.end);
    let st = still_frames(s, stills);
    let fs: Vec<String> = st.iter().map(|f| format!("f{f}")).collect();
    let num = |x: f32| kiln_oracle::report::num(x as f64, 2);
    let mut t = String::new();
    for o in &s.objects {
        let Some(tr) = anim
            .tracks
            .get(&o.id)
            .and_then(|v| v.iter().find(|t| t.prop == Prop::Morph))
        else {
            continue;
        };
        let names: Vec<String> = match &o.kind {
            ObjKind::Mesh(mi) => s
                .mesh(mi.mesh)
                .map(|m| m.targets.clone())
                .unwrap_or_default(),
            _ => vec![],
        };
        let vals: Vec<(i32, Vec<f32>)> = (a..=b)
            .map(|f| (f, kiln_io::extras::sample(tr, f as f32)))
            .collect();
        let n = vals.first().map(|v| v.1.len()).unwrap_or(0);
        let mut parts = vec![];
        let mut warn = String::new();
        for k in 0..n.min(8) {
            let ys: Vec<(i32, f32)> = vals.iter().map(|(f, v)| (*f, v[k])).collect();
            let (lo, hi) = ys
                .iter()
                .fold((f32::MAX, f32::MIN), |m, y| (m.0.min(y.1), m.1.max(y.1)));
            if hi - lo < 0.05 {
                continue;
            }
            // runs of frames over 0.5
            let mut runs: Vec<(i32, i32)> = vec![];
            for (f, y) in &ys {
                if *y > 0.5 {
                    match runs.last_mut() {
                        Some(r) if r.1 == f - 1 => r.1 = *f,
                        _ => runs.push((*f, *f)),
                    }
                }
            }
            let rs: Vec<String> = runs
                .iter()
                .take(6)
                .map(|r| {
                    if r.0 == r.1 {
                        format!("f{}", r.0)
                    } else {
                        format!("f{}-{}", r.0, r.1)
                    }
                })
                .collect();
            let name = names.get(k).cloned().unwrap_or_else(|| format!("t{k}"));
            let over = if rs.is_empty() {
                "never over 0.5".to_string()
            } else {
                format!("over 0.5 {}", rs.join(","))
            };
            parts.push(format!("{name} {}..{} {over}", num(lo), num(hi)));
            let at_stills = st
                .iter()
                .all(|f| ys.iter().find(|y| y.0 == *f).is_none_or(|y| y.1 <= 0.5));
            if !runs.is_empty() && at_stills {
                warn += &format!(
                    "\n! {} {name} goes to {} ({}) but is under 0.5 at every still {}: the stills never show it; key it over a still or move it there",
                    o.name,
                    num(hi),
                    rs.join(","),
                    fs.join(",")
                );
            }
        }
        if !parts.is_empty() {
            t += &format!("\nmorph {}: {}{warn}", o.name, parts.join("; "));
        }
    }
    t
}

/// `contact ...` for skinned meshes over the clip (a walking body): the gap between the lowest
/// point and the surface below, every twelfth of the clip, `!` past 3 cm floating or 1 cm sunk.
/// Agent test v7 character r2 measured this with 5 bpy runs after `amp hips pos=true`.
fn contact_line(pr: &mut Project, s: &Scene) -> String {
    let (a, b) = (s.timeline.start, s.timeline.end);
    let step = ((b - a) / 12).max(1);
    let g0 = pr.geo(s, a);
    let skinned: Vec<(Id, String)> = g0
        .insts
        .iter()
        .filter(|k| k.mesh.skin.is_some())
        .map(|k| (k.id, k.name.clone()))
        .take(2)
        .collect();
    let num = |x: f32| kiln_oracle::report::num(x as f64 * 100.0, 1);
    let mut t = String::new();
    for (id, name) in skinned {
        let mut v: Vec<(i32, f32, String)> = vec![];
        let mut f = a;
        while f <= b {
            let g = pr.geo(s, f);
            if let Some(k) = g.inst(id) {
                let on = kiln_oracle::support(&g, k);
                if crate::view::sea_below(s, &g, k, &on).is_some() {
                    f += step;
                    continue;
                }
                match on {
                    kiln_oracle::Support::On(js) => v.push((
                        f,
                        0.0,
                        js.first()
                            .map(|j| g.insts[*j].name.clone())
                            .unwrap_or_default(),
                    )),
                    kiln_oracle::Support::Floats(j, d) => v.push((f, d, g.insts[j].name.clone())),
                    kiln_oracle::Support::Sunk(j, d) => v.push((f, -d, g.insts[j].name.clone())),
                    _ => {}
                }
            }
            f += step;
        }
        let (Some(lo), Some(hi)) = (
            v.iter().min_by(|x, y| x.1.total_cmp(&y.1)),
            v.iter().max_by(|x, y| x.1.total_cmp(&y.1)),
        ) else {
            continue;
        };
        t += &format!(
            "\ncontact {name}: lowest point {} to {} cm above {} over f{a}..{b} (every {step} f)",
            num(lo.1),
            num(hi.1),
            hi.2
        );
        if hi.1 > 0.03 {
            t += &format!(
                "\n! {name} floats {} cm above {} at f{}: a walking foot stays down",
                num(hi.1),
                hi.2,
                hi.0
            );
        }
        if lo.1 < -0.01 {
            t += &format!(
                "\n! {name} sinks {} cm into {} at f{}",
                num(-lo.1),
                lo.2,
                lo.0
            );
        }
    }
    t
}

// ---------------------------------------------------------------- camera and light

/// Thin-lens blur (circle of confusion) in pixels for something at distance `d` when the camera
/// focuses at `focus`: `c = f² |d - focus| / (N d (focus - f))`, scaled from the sensor span to
/// the pixels across it ([`sensor_span`]). Cycles uses this thin-lens model (Blender `intern/cycles/blender/camera.cpp`:
/// aperture size = focal length / (2 f-stop)).
///
/// ```
/// // K6 product: 50 mm at f/1.4 focused at 4.34 m, back wall about 6.6 m away, 1920 px wide
/// let px = kiln_mcp::review::blur_px(50.0, 36.0, 1.4, 4.34, 6.6, 1920);
/// assert!((px - 7.6).abs() < 0.3, "{px}");
/// ```
pub fn blur_px(lens: f32, sensor: f32, fstop: f32, focus: f32, d: f32, span_px: u32) -> f32 {
    let f = lens / 1000.0;
    let c = f * f * (d - focus).abs() / (fstop * d * (focus - f).max(1e-4));
    c / (sensor / 1000.0) * span_px as f32
}

/// The sensor size (mm) the frame spans and the pixels across it: the width with `sensor` for a
/// horizontal (or landscape auto) fit, the height otherwise, with `sensor_height` for a Vertical
/// fit (Blender `BKE_camera_sensor_size`, as kiln-io's export and kiln-oracle).
///
/// ```
/// use kiln_ir::{Camera, SensorFit};
/// let mut c = Camera { sensor: 36.0, sensor_height: 24.0, ..Camera::default() };
/// assert_eq!(kiln_mcp::review::sensor_span(&c, [1920, 1080]), (36.0, 1920));
/// assert_eq!(kiln_mcp::review::sensor_span(&c, [1080, 1920]), (36.0, 1920)); // auto portrait: height
/// c.fit = SensorFit::Vertical;
/// assert_eq!(kiln_mcp::review::sensor_span(&c, [1080, 1920]), (24.0, 1920));
/// assert_eq!(kiln_mcp::review::sensor_span(&c, [1920, 1080]), (24.0, 1080));
/// ```
pub fn sensor_span(c: &kiln_ir::Camera, res: [u32; 2]) -> (f32, u32) {
    let aspect = res[0] as f32 / res[1].max(1) as f32;
    if kiln_io::conv::fits_width(c.fit, aspect) {
        (c.sensor, res[0])
    } else if c.fit == kiln_ir::SensorFit::Vertical {
        (c.sensor_height, res[1])
    } else {
        (c.sensor, res[1])
    }
}

/// Depth of field the camera asks for (`fstop=`) against what it shows: background blur at the
/// 80th-percentile depth of the view. Under 12 px at 1080p the judge calls it mild (K6 product:
/// 7.6 px, "DOF mild", "weak depth of field"). Gives the f-stop or the lens that reaches 16 px.
fn dof_line(s: &Scene, geo: &Geo, cam: &CamView) -> String {
    let Some(ObjKind::Camera(c)) = s.object(cam.id).map(|o| &o.kind) else {
        return String::new();
    };
    let Some(d) = &c.dof else {
        return String::new();
    };
    let mut ts = vec![];
    for y in 0..9 {
        for x in 0..16 {
            let (o, dir) = cam.ray((x as f64 + 0.5) / 16.0, (y as f64 + 0.5) / 9.0);
            if let Some((_, t)) = geo.ray(o, dir, f32::MAX, RayOpts::SEEN) {
                ts.push(t);
            }
        }
    }
    if ts.len() < 10 || d.focus <= 0.0 {
        return String::new();
    }
    ts.sort_by(|a, b| a.total_cmp(b));
    let bg = ts[ts.len() * 8 / 10];
    let (sensor, span) = sensor_span(c, cam.res);
    // at 1080p: the frame's long side as 1920 px
    let long = cam.res[0].max(cam.res[1]).max(1);
    let px = blur_px(c.lens, sensor, d.fstop, d.focus, bg, span) * 1920.0 / long as f32;
    let num = |x: f32, k: usize| kiln_oracle::report::num(x as f64, k);
    let mut t = format!(
        "\ndof f/{} focus {} m: background ({} m) blurs {} px at 1080p",
        num(d.fstop, 1),
        num(d.focus, 2),
        num(bg, 1),
        num(px, 1)
    );
    if px < 12.0 {
        let n = d.fstop * px / 16.0;
        let cname = s
            .object(cam.id)
            .map(|o| o.name.as_str())
            .unwrap_or("Camera");
        let fx = if n >= 1.2 {
            fix(&format!("cam {cname} fstop={}", num(n, 1)))
        } else {
            // same framing with a longer lens: distance grows with the lens, blur with it
            let k = (16.0 / px).min(3.0);
            format!(
                ": lens={} with the camera {}x as far (same framing), or move the subject away from the background",
                num(c.lens * k, 0),
                num(k, 1)
            )
        };
        t += &format!(
            "\n! depth of field barely shows ({} px; the judge calls under 12 px mild){fx}",
            num(px, 1)
        );
    }
    t
}

/// Each sun's share of the view it lights, with `!` under 4% (K6 product: "no sunlight patch",
/// "weak sunlight").
fn sun_lines(s: &Scene, geo: &Geo, cam: &CamView) -> String {
    let mut t = String::new();
    for o in &s.objects {
        let ObjKind::Light(l) = &o.kind else { continue };
        if l.kind != LightKind::Sun {
            continue;
        }
        let Some(r) = kiln_oracle::lands(s, geo, cam, o.id, 32) else {
            continue;
        };
        let pct = 100.0 * r.lit as f64 / r.n.max(1) as f64;
        if pct < 4.0 {
            t += &format!("\n! sun {} lights {}% of the view: no sunlit patch reads; turn it (rot=) so it falls through the opening onto the floor or table in view (inspect what=light sel={})", o.name, kiln_oracle::report::num(pct, 1), o.name);
        }
    }
    t
}

/// `!` when an emissive material is in view with bloom off. Blender's Glare node (Bloom) makes
/// the glow, and A' motion set threshold .8, strength .5-.55, size .38-.55 (v5 diffs).
fn bloom_line(s: &Scene, probes: &[Probe]) -> String {
    if s.render.bloom.is_some() {
        return String::new();
    }
    match probes.iter().find(|p| p.1.is_some_and(|b| b.1 == " emit")) {
        Some(p) => format!(
            "\n! {} glows with bloom off{}",
            p.0,
            fix("bloom threshold=0.8 strength=0.5 size=0.5")
        ),
        None => String::new(),
    }
}
