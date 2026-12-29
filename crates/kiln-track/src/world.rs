//! Floor, up and metres for a solved clip, and the `.kiln` text of its camera.

use crate::ba::Cam;
use crate::klt::Track;
use crate::solve::Solved;
use crate::Error;
use kiln_ir::math;
use nalgebra::{Matrix3, Vector2, Vector3};
use std::fmt::Write;

type V3 = Vector3<f64>;

/// What the agent knows about the place. Places in the picture are 0..1 from the top left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// This part of the picture (two corners) in this frame is floor.
    pub floor: Option<([f64; 4], usize)>,
    /// Two places on the floor in this frame are so many metres apart.
    pub size: Option<([f64; 4], f64, usize)>,
    /// Metres from the floor to the camera in the first frame.
    pub height: Option<f64>,
}

/// Height of the camera when nobody says one, metres.
const HEIGHT: f64 = 1.5;

/// The camera in Kiln's world: metres, z up, the floor at 0.
#[derive(Clone, Debug)]
pub struct Placed {
    pub pos: Vec<[f64; 3]>,
    /// Blender XYZ angles, radians, without jumps.
    pub rot: Vec<[f64; 3]>,
    /// Points on the floor, then others.
    pub ground: Vec<[f64; 3]>,
    pub marks: Vec<[f64; 3]>,
    /// What was guessed.
    pub notes: Vec<String>,
    /// Focal length, mm on a 36 mm wide sensor.
    pub lens: f64,
}

struct Plane {
    n: V3,
    /// `n . x` on the plane.
    d: f64,
}

impl Plane {
    fn over(&self, x: &V3) -> f64 {
        self.n.dot(x) - self.d
    }

    /// Where the ray from `o` along `r` meets it.
    fn hit(&self, o: &V3, r: &V3) -> Option<V3> {
        let k = -self.over(o) / self.n.dot(r);
        (k.is_finite() && k > 0.0).then(|| o + r * k)
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// The plane most of `x` lies on; `up` limits how it may lean.
fn plane(x: &[V3], thick: f64, up: V3, lean: f64, eyes: &[V3]) -> Option<(Plane, Vec<usize>)> {
    let mut best: Option<(Plane, Vec<usize>)> = None;
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut roll = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % x.len().max(1) as u64) as usize
    };
    let on = |p: &Plane| (0..x.len()).filter(|i| p.over(&x[*i]).abs() < thick).collect::<Vec<_>>();
    for _ in 0..600 {
        let (a, b, c) = (x[roll()], x[roll()], x[roll()]);
        let n = (b - a).cross(&(c - a));
        if n.norm() < 1e-12 {
            continue;
        }
        let n = n.normalize() * n.dot(&up).signum();
        let p = Plane { n, d: n.dot(&a) };
        if n.dot(&up) < lean || eyes.iter().any(|e| p.over(e) < thick) {
            continue;
        }
        let i = on(&p);
        if best.as_ref().is_none_or(|b| i.len() > b.1.len()) {
            best = Some((p, i));
        }
    }
    let (mut p, mut i) = best?;
    for _ in 0..3 {
        if i.len() < 3 {
            return None;
        }
        let m = i.iter().map(|i| x[*i]).sum::<V3>() / i.len() as f64;
        let c = i.iter().map(|i| (x[*i] - m) * (x[*i] - m).transpose()).sum::<Matrix3<f64>>();
        let e = c.symmetric_eigen();
        let n: V3 = e.eigenvectors.column(e.eigenvalues.imin()).into();
        let n = n * n.dot(&up).signum();
        p = Plane { n, d: n.dot(&m) };
        i = on(&p);
    }
    Some((p, i))
}

fn spread(x: Vec<V3>, n: usize) -> Vec<V3> {
    // each next one is the farthest from those taken
    let mut out: Vec<V3> = x.first().copied().into_iter().collect();
    while out.len() < n.min(x.len()) {
        let far = |p: &V3| out.iter().map(|o| (o - p).norm()).fold(f64::INFINITY, f64::min);
        match x.iter().max_by(|a, b| far(a).total_cmp(&far(b))) {
            Some(p) => out.push(*p),
            None => break,
        }
    }
    out
}

/// Turn, move and size the solved clip so that the floor is z = 0 and lengths are metres.
pub fn level(s: &Solved, tracks: &[Track], w: usize, h: usize, ask: &Ask) -> Result<Placed, Error> {
    let mut notes = vec![];
    let eyes: Vec<V3> = s.cams.iter().map(Cam::pos).collect();
    let up = s.cams.iter().map(|c| -V3::from(c.r.row(1).transpose())).sum::<V3>().normalize();
    let first = s.cams[0];
    let all: Vec<V3> = s.pts.iter().map(|p| p.0).collect();
    let deep = median(all.iter().map(|x| (first.r * x + first.t).z.abs()).collect());
    let bad_frame = |f: usize| Error::new("E_ARG", format!("frame {f} is not in the solved part"), "");
    let (floor, on) = match ask.floor {
        Some((r, f)) => {
            let part = |t: usize| {
                let p = tracks[t].get(f)?;
                let (x, y) = (p[0] / w as f64, p[1] / h as f64);
                let into = |v: f64, a: f64, b: f64| v >= a.min(b) && v <= a.max(b);
                Some(into(x, r[0], r[2]) && into(y, r[1], r[3]))
            };
            if f >= s.cams.len() {
                return Err(bad_frame(f));
            }
            let x: Vec<V3> = s.pts.iter().filter(|p| part(p.1) == Some(true)).map(|p| p.0).collect();
            if x.len() < 6 {
                let m = format!("only {} followed points lie in the part of the picture called floor", x.len());
                return Err(Error::new("E_FLOOR", m, "name a larger part, or one with more texture; or leave --floor away"));
            }
            let n = x.len();
            let found = plane(&x, 0.01 * deep, up, 0.2, &eyes[f..=f]).filter(|p| p.1.len() * 2 > n);
            let Some((p, _)) = found else {
                let m = "that part of the picture is not one flat floor below the camera";
                return Err(Error::new("E_FLOOR", m, "name a part with nothing but floor in it"));
            };
            let on: Vec<usize> = (0..all.len()).filter(|i| p.over(&all[*i]).abs() < 0.01 * deep).collect();
            (p, on)
        }
        None => match plane(&all, 0.008 * deep, up, 0.86, &eyes).filter(|p| p.1.len() >= 12) {
            Some((p, on)) => {
                notes.push(format!(
                    "the floor is a guess: the largest level plane below the camera, {} points; say it with --floor",
                    on.len()
                ));
                (p, on)
            }
            None => {
                let mut z: Vec<f64> = all.iter().map(|x| up.dot(x)).collect();
                z.sort_by(f64::total_cmp);
                let d = z.get(z.len() / 20).copied().unwrap_or(0.0).min(up.dot(&eyes[0]) - 0.1 * deep);
                notes.push("no floor was found: level is where the camera was held level; say it with --floor".into());
                (Plane { n: up, d }, vec![])
            }
        },
    };
    let ray = |uv: [f64; 2], f: usize| {
        let p = Vector2::new((uv[0] - 0.5) * w as f64, (uv[1] - 0.5) * h as f64);
        s.cams[f].r.transpose() * s.lens.ray(p)
    };
    let scale = match (ask.size, ask.height) {
        (Some((r, metres, f)), _) => {
            if f >= s.cams.len() {
                return Err(bad_frame(f));
            }
            let at = |x: f64, y: f64| floor.hit(&eyes[f], &ray([x, y], f));
            let (Some(a), Some(b)) = (at(r[0], r[1]), at(r[2], r[3])) else {
                let m = "a place given with --size is above the horizon, not on the floor";
                return Err(Error::new("E_SIZE", m, "both places must lie on the floor"));
            };
            let d = (a - b).norm();
            if d < 1e-3 * deep || metres <= 0.0 {
                return Err(Error::new("E_SIZE", "the two places given with --size are the same", ""));
            }
            metres / d
        }
        (None, height) => {
            if height.is_none() {
                notes.push(format!("the size is a guess: the camera {HEIGHT} m above the floor; say it with --size or --height"));
            }
            height.unwrap_or(HEIGHT) / floor.over(&eyes[0]).max(1e-9)
        }
    };
    let z = floor.n;
    let look: V3 = first.r.row(2).transpose();
    let head: V3 = -V3::from(first.r.row(1).transpose());
    let level = |v: V3| v - z * v.dot(&z);
    let y = if level(look).norm() > 0.1 { level(look) } else { level(head) }.normalize();
    let x = y.cross(&z);
    let turn = Matrix3::from_rows(&[x.transpose(), y.transpose(), z.transpose()]);
    let below = eyes[0] - z * floor.over(&eyes[0]);
    let middle = floor.hit(&eyes[0], &look).filter(|p| (p - below).norm() < 10.0 * floor.over(&eyes[0]));
    let o = middle.unwrap_or(below);
    let to = |p: &V3| turn * (p - o) * scale;

    let mut rot: Vec<[f64; 3]> = vec![];
    for c in &s.cams {
        // x to the right, y up, looking along -z
        let a = turn * c.r.transpose() * Matrix3::from_diagonal(&V3::new(1.0, -1.0, -1.0));
        let row = |i: usize| [a[(i, 0)], a[(i, 1)], a[(i, 2)], 0.0];
        let e = math::quat_to_euler(math::mat4_decompose(&[row(0), row(1), row(2), [0.0, 0.0, 0.0, 1.0]]).1);
        rot.push(match rot.last() {
            Some(l) => near(e, *l),
            None => e,
        });
    }
    let ground = spread(on.iter().map(|i| to(&all[*i])).collect(), 8);
    // marks: only points seen from well apart, as the depth of the others is weak; and nothing below the floor
    let apart = |i: usize| {
        let seen: Vec<V3> = (0..eyes.len()).filter(|f| tracks[s.pts[i].1].get(*f).is_some()).map(|f| all[i] - eyes[f]).collect();
        seen.first().zip(seen.last()).map_or(0.0, |(a, b)| a.angle(b))
    };
    let wide: Vec<f64> = (0..all.len()).map(apart).collect();
    let enough = median(wide.clone());
    let good = |i: &usize| on.binary_search(i).is_err() && wide[*i] >= enough && floor.over(&all[*i]) > 0.0;
    let rest = (0..all.len()).filter(good).map(|i| to(&all[i])).collect();
    Ok(Placed {
        pos: eyes.iter().map(|e| to(e).into()).collect(),
        rot,
        ground: ground.into_iter().map(Into::into).collect(),
        marks: spread(rest, 8).into_iter().map(Into::into).collect(),
        notes,
        lens: 36.0 * s.lens.f / w.max(h) as f64,
    })
}

/// The same turn written with the angles nearest to `old`.
pub fn near(e: [f64; 3], old: [f64; 3]) -> [f64; 3] {
    use std::f64::consts::{PI, TAU};
    let wrap = |e: [f64; 3]| [0, 1, 2].map(|k| e[k] + ((old[k] - e[k]) / TAU).round() * TAU);
    let far = |e: &[f64; 3]| (0..3).map(|k| (e[k] - old[k]).powi(2)).sum::<f64>();
    let (a, b) = (wrap(e), wrap([e[0] + PI, PI - e[1], e[2] + PI]));
    if far(&a) <= far(&b) {
        a
    } else {
        b
    }
}

/// What the text says about the clip.
#[derive(Clone, Debug)]
pub struct About {
    pub file: String,
    pub scene: String,
    pub fps: f64,
    pub res: [usize; 2],
    /// Number of the first solved frame.
    pub first: usize,
    /// One line for the head of the file.
    pub line: String,
}

/// The `.kiln` text: a camera `Real` with a key a frame, and points as empties.
pub fn text(p: &Placed, a: &About) -> String {
    let list = |v: &[f64; 3], k: f64| {
        let [x, y, z] = v.map(|x| (x * k).round() / k + 0.0);
        format!("{x},{y},{z}")
    };
    let last = a.first + p.pos.len() - 1;
    let fps = (a.fps * 1000.0).round() / 1000.0;
    let mut t = format!(
        "kiln 1\n# {}\n# {}\nscene {}\ntimeline fps={fps} frames={}..{last}\nrender res={}x{}\n",
        a.file, a.line, a.scene, a.first, a.res[0], a.res[1]
    );
    let deg = p.rot.iter().map(|r| r.map(f64::to_degrees)).collect::<Vec<_>>();
    let _ = writeln!(t, "cam Real lens={:.3} sensor=36 pos={} rot={}", p.lens, list(&p.pos[0], 1e5), list(&deg[0], 1e4));
    for (name, v) in [("Ground", &p.ground), ("Mark", &p.marks)] {
        for (i, x) in v.iter().enumerate() {
            let _ = writeln!(t, "obj {name}{} pos={}", i + 1, list(x, 1e3));
        }
    }
    t += "clip real\n";
    for (prop, v, k) in [("pos", &p.pos, 1e5), ("rot", &deg, 1e4)] {
        let _ = write!(t, "track real Real.{prop} linear");
        for (f, x) in v.iter().enumerate() {
            let _ = write!(t, " {}:{}", a.first + f, list(x, k));
        }
        t.push('\n');
    }
    t
}
