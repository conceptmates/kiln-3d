//! Sounds driven by the picture: speed, height, distance and side of an object of the scene strip on screen, read off
//! the renderer's own animated scene (CPU only: no frame is rendered).
use crate::sources::strip_scene;
use crate::{Error, Result};
use kiln_ir::seq::{Drive, Motion, Sequence, Strip, StripKind};
use kiln_ir::Scene;
use kiln_render::{FrameDeltas, IrOptions, IrSource, SceneSource};
use std::collections::HashMap;
use std::path::Path;

/// Readings per timeline frame.
const STEPS: i32 = 4;

/// A motion value over the timeline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    from: f64,
    val: Vec<f32>,
}

impl Curve {
    /// Value at a (fractional) timeline frame.
    pub fn at(&self, f: f64) -> f32 {
        if self.val.is_empty() {
            return 0.0;
        }
        let x = ((f - self.from) * STEPS as f64).clamp(0.0, (self.val.len() - 1) as f64);
        let i = x as usize;
        let b = self.val[(i + 1).min(self.val.len() - 1)];
        self.val[i] + (b - self.val[i]) * (x - i as f64) as f32
    }
}

/// What a sound mix takes from the picture: frame rates of the scenes strips show, and motion curves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links {
    /// Frame rate of each scene strip, by strip name.
    pub scene_fps: HashMap<String, f32>,
    pub(crate) curves: HashMap<(String, Motion), Curve>,
}

impl Links {
    /// The curve of a drive; `None` for one that was not measured.
    pub fn curve(&self, d: &Drive) -> Option<&Curve> {
        self.curves.get(&(d.obj.clone(), d.what))
    }

    /// Distance and side of the place `at`, as the camera on screen hears it.
    pub(crate) fn place(&self, at: &str) -> Option<[&Curve; 2]> {
        let c = |what| self.curves.get(&(at.to_string(), what));
        Some([c(Motion::Dist)?, c(Motion::Side)?])
    }
}

/// One loaded scene: where things are at a time.
pub(crate) struct Stage {
    src: IrSource,
    start: f64,
    fps: f64,
    d: FrameDeltas,
}

impl Stage {
    pub fn new(sc: &Scene, dir: &Path) -> Result<Stage> {
        let mut assets = kiln_render::Assets::new(dir);
        let src = IrSource::new(sc, &mut assets, &IrOptions::default())
            .map_err(|e| Error::new("E_RENDER", e.to_string(), ""))?;
        Ok(Stage {
            src,
            start: sc.timeline.start as f64,
            fps: sc.timeline.fps.max(1e-3) as f64,
            d: FrameDeltas::default(),
        })
    }

    /// Distance and side of the point `p` for the camera, `f` frames after the scene's first.
    pub fn heard(&mut self, p: [f64; 3], f: f64) -> [f64; 2] {
        let at = format!("{},{},{}", p[0], p[1], p[2]);
        self.place(&at, f).map_or([0.0; 2], |[p, cam, right]| {
            [dist(p, cam), side(p, cam, right)]
        })
    }

    /// Origin of `obj`, the camera and what is right for it at scene frame `f`, metres, z up.
    fn place(&mut self, obj: &str, f: f64) -> Option<[[f64; 3]; 3]> {
        self.d.clear();
        self.src.sample((self.start + f) / self.fps, &mut self.d);
        let snap = &self.src.snapshot().scene;
        let view = self.d.camera.unwrap_or(snap.camera);
        let right = (view.target - view.pos).cross(view.up);
        let [cam, right] = [view.pos, right].map(|v| [v.x, v.y, v.z].map(f64::from));
        let long = dist(right, [0.0; 3]).max(1e-9);
        let right = right.map(|v| v / long);
        if let Some(p) = kiln_ir::seq::point(obj) {
            return Some([p, cam, right]);
        }
        let o = self.src.ir().objects.iter().find(|o| o.name == obj)?;
        if matches!(o.kind, kiln_ir::ObjKind::Camera(_)) {
            return Some([cam, cam, right]);
        }
        let i = *self.src.objects_of(o.id).first()?;
        let m = self
            .d
            .transforms
            .iter()
            .find(|t| t.0 == i)
            .map(|t| t.1)
            .or_else(|| snap.objects.get(i as usize).map(|o| o.transform))?;
        let p = m.transform_point(Default::default());
        Some([[p.x, p.y, p.z].map(f64::from), cam, right])
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
}

/// -1 left .. 1 right of the camera.
fn side(p: [f64; 3], cam: [f64; 3], right: [f64; 3]) -> f64 {
    let across: f64 = (0..3).map(|k| (p[k] - cam[k]) * right[k]).sum();
    across / dist(p, cam).max(1e-9)
}

/// Read everything the sounds of `q` need from its scene strips. Costs nothing when no sound asks.
pub fn links(q: &Sequence, own: Option<&Scene>, dir: &Path, fps: f32) -> Result<Links> {
    let mut out = Links::default();
    let mut drives: Vec<(&kiln_ir::seq::Sound, &str, Motion)> = vec![];
    for s in &q.sounds {
        let from = [&s.vol_from, &s.pitch_from, &s.lowpass_from]
            .into_iter()
            .flatten();
        drives.extend(from.map(|d| (s, d.obj.as_str(), d.what)));
        drives.extend(
            s.at.iter()
                .flat_map(|at| [Motion::Dist, Motion::Side].map(|m| (s, at.as_str(), m))),
        );
    }
    // a point is in every scene
    let knows = |sc: &Scene, obj: &str| {
        kiln_ir::seq::point(obj).is_some() || sc.objects.iter().any(|o| o.name == obj)
    };
    let mut scenes: HashMap<(String, Option<String>), (Scene, std::path::PathBuf)> = HashMap::new();
    for t in &q.strips {
        let StripKind::Scene { scene, cam } = &t.kind else {
            continue;
        };
        let followed = q.sounds.iter().any(|s| s.follow.as_ref() == Some(&t.name));
        if !followed && drives.is_empty() {
            continue;
        }
        let key = (scene.clone(), cam.clone());
        if !scenes.contains_key(&key) {
            scenes.insert(key.clone(), strip_scene(t, own, dir)?);
        }
        out.scene_fps
            .insert(t.name.clone(), scenes[&key].0.timeline.fps);
    }
    let mut stages: HashMap<(String, Option<String>), Stage> = HashMap::new();
    for (s, obj, what) in drives {
        let key = (obj.to_string(), what);
        if out.curves.contains_key(&key) {
            continue;
        }
        // over everything any sound could ask for
        let (a, b) = q.sounds.iter().fold((s.frames[0], s.frames[1]), |r, s| {
            (r.0.min(s.frames[0]), r.1.max(s.frames[1]))
        });
        let mut val: Vec<Option<f32>> = vec![None; ((b + 1 - a) * STEPS + 1) as usize];
        let mut why = "no scene strip is on screen while it plays".to_string();
        for (i, t) in q.strips.iter().enumerate() {
            let StripKind::Scene { scene, cam } = &t.kind else {
                continue;
            };
            let k = (scene.clone(), cam.clone());
            let (sc, sdir) = &scenes[&k];
            if !knows(sc, obj) {
                why = format!("scene {} has no object '{obj}'", sc.name);
                continue;
            }
            // frames on which this is the top strip that has the object
            let has = |u: &Strip| match &u.kind {
                StripKind::Scene { scene, cam } => scenes
                    .get(&(scene.clone(), cam.clone()))
                    .is_some_and(|s| knows(&s.0, obj)),
                _ => false,
            };
            let mine = |f: i32| {
                t.covers(f)
                    && !q
                        .strips
                        .iter()
                        .enumerate()
                        .any(|(j, u)| j != i && u.ch > t.ch && u.covers(f) && has(u))
            };
            if !stages.contains_key(&k) {
                stages.insert(k.clone(), Stage::new(sc, sdir)?);
            }
            let Some(stage) = stages.get_mut(&k) else {
                continue;
            };
            let clock = t.clock();
            let edge = |f: f64| f.clamp(t.frames[0] as f64, t.frames[1] as f64);
            let mut place = |f: f64| stage.place(obj, clock.at(edge(f)));
            // consecutive readings share their poses
            let mut last: Option<(i32, [[[f64; 3]; 3]; 2])> = None;
            let mut end = None;
            for (n, v) in val.iter_mut().enumerate() {
                let g = a * STEPS + n as i32;
                let f = g as f64 / STEPS as f64;
                if !mine(g.div_euclid(STEPS).min(b)) {
                    continue;
                }
                // the strip's last frame stands still in the picture, not in the sound
                if f > t.frames[1] as f64 && end.is_some() {
                    *v = end;
                    continue;
                }
                let step = 1.0 / STEPS as f64;
                let read = match last {
                    Some((k, [_, here])) if k == g - 1 => place(f + step).map(|next| [here, next]),
                    _ => place(f).zip(place(f + step)).map(|(h, n)| [h, n]),
                };
                let Some([here, next]) = read else {
                    why = format!("'{obj}' has no mesh to follow; name a part of it, or a camera");
                    break;
                };
                let before = match last {
                    Some((k, [p, _])) if k == g - 1 => p,
                    _ => match place(f - step) {
                        Some(p) => p,
                        None => break,
                    },
                };
                let span = (edge(f + step) - edge(f - step)) / fps.max(1e-3) as f64;
                *v = Some(match what {
                    Motion::Speed if span > 0.0 => dist(before[0], next[0]) / span,
                    Motion::Speed => 0.0,
                    Motion::Height => here[0][2],
                    Motion::Dist => dist(here[0], here[1]),
                    Motion::Side => side(here[0], here[1], here[2]),
                } as f32);
                end = *v;
                last = Some((g, [here, next]));
            }
        }
        // where the object is not on screen its last value holds (before the first: the first)
        let Some(first) = val.iter().flatten().next().copied() else {
            return Err(Error::new(
                "E_REF",
                format!("sound {}: {obj}.{}: {why}", s.name, what.name()),
                "name an object with a mesh, or a camera, of a scene strip",
            ));
        };
        let mut hold = first;
        let val = val
            .into_iter()
            .map(|v| {
                hold = v.unwrap_or(hold);
                hold
            })
            .collect();
        out.curves.insert(
            key,
            Curve {
                from: a as f64,
                val,
            },
        );
    }
    Ok(out)
}
