//! Sounds made by the physics: one strike for every hit of the bodies named, at its moment, place and speed. The strike
//! is a file, or built here from what the thing is made of ([`strike`]).
use crate::audio::{pan_gains, RATE};
use crate::motion::Stage;
use crate::sources::strip_scene;
use crate::{Error, Result};
use kiln_io::glb::Assets;
use kiln_ir::seq::{Sequence, Sound, StripKind};
use kiln_ir::Scene;
use kiln_phys::Report;
use std::collections::HashMap;
use std::path::Path;

/// Readings of a strip's clock per frame: a hit falls between two of them.
const STEPS: i32 = 8;
/// A hit this fast (m/s) has full level.
const LOUD: f64 = 5.0;
/// More strikes than this in one sound are noise: the loudest stay.
const MOST: usize = 2000;

/// One hit as it is heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Strike {
    /// Timeline frame.
    pub at: f64,
    /// Level of the left and right channel.
    pub gain: [f32; 2],
    /// Speed of the impact, m/s.
    pub speed: f64,
    /// What the struck thing is made of: one of [`kiln_ir::seq::HIT_KINDS`].
    pub kind: &'static str,
    /// Its size, m (edge of a cube of its mass).
    pub size: f64,
    /// Its name.
    pub body: String,
}

/// `Ball`, `Box*`, `*` or a list of them.
fn named(list: &str, name: &str) -> bool {
    list.split(',')
        .map(str::trim)
        .any(|p| match p.strip_suffix('*') {
            Some(head) => name.starts_with(head),
            None => p == name,
        })
}

/// What object `name` sounds like: by the words in its and its material's name, then by how the material looks.
fn kind_of(s: &Scene, name: &str) -> &'static str {
    const WORDS: [(&str, &str); 26] = [
        ("wood", "wood"),
        ("oak", "wood"),
        ("pine", "wood"),
        ("crate", "wood"),
        ("plank", "wood"),
        ("metal", "metal"),
        ("steel", "metal"),
        ("iron", "metal"),
        ("gold", "metal"),
        ("coin", "metal"),
        ("brass", "metal"),
        ("copper", "metal"),
        ("chrome", "metal"),
        ("glass", "glass"),
        ("crystal", "glass"),
        ("ceramic", "glass"),
        ("porcelain", "glass"),
        ("stone", "stone"),
        ("rock", "stone"),
        ("concrete", "stone"),
        ("brick", "stone"),
        ("marble", "stone"),
        ("plastic", "plastic"),
        ("rubber", "rubber"),
        ("cushion", "soft"),
        ("fabric", "soft"),
    ];
    let Some(o) = s.objects.iter().find(|o| o.name == name) else {
        return "wood";
    };
    let of_mesh = match &o.kind {
        kiln_ir::ObjKind::Mesh(i) => s
            .meshes
            .iter()
            .find(|m| m.id == i.mesh)
            .and_then(|m| m.mats.first().copied()),
        _ => None,
    };
    let mat = o
        .mats
        .first()
        .copied()
        .or(of_mesh)
        .and_then(|id| s.materials.iter().find(|m| m.id == id));
    let words = format!("{} {}", mat.map_or("", |m| &m.name), name).to_lowercase();
    if let Some(w) = WORDS.iter().find(|w| words.contains(w.0)) {
        return w.1;
    }
    match mat {
        Some(m) if m.metal > 0.5 => "metal",
        Some(m) if m.transmission > 0.5 => "glass",
        Some(m) if m.rough < 0.35 => "plastic",
        _ => "wood",
    }
}

/// The physics report of a scene (its bake is read when it is there).
fn report(s: &Scene, dir: &Path) -> Result<Report> {
    let mut assets = Assets::new(dir);
    let (low, _) = kiln_io::code::lowered(s, &mut assets).map_err(|e| {
        Error::new(
            "E_CODE",
            e.first().map(|e| e.to_string()).unwrap_or_default(),
            "",
        )
    })?;
    let low = kiln_io::water::without(&low);
    kiln_io::phys::bake(&low, &mut assets, kiln_io::phys::Cache::Use)
        .map(|b| b.report)
        .map_err(|e| Error::new("E_PHYS", e.to_string(), "kiln check <scene> says more"))
}

/// The strikes of the `hits=` sound `s`, in timeline order.
pub fn strikes(q: &Sequence, s: &Sound, own: Option<&Scene>, dir: &Path) -> Result<Vec<Strike>> {
    let list = s.hits.as_deref().unwrap_or("*");
    let mut out = vec![];
    let mut bodies: Vec<String> = vec![];
    let mut done: HashMap<(String, Option<String>), (Scene, Report, Stage)> = HashMap::new();
    for (i, t) in q.strips.iter().enumerate() {
        let StripKind::Scene { scene, cam } = &t.kind else {
            continue;
        };
        let (a, b) = (t.frames[0].max(s.frames[0]), t.frames[1].min(s.frames[1]));
        if a > b {
            continue;
        }
        let key = (scene.clone(), cam.clone());
        if !done.contains_key(&key) {
            let (sc, sdir) = strip_scene(t, own, dir)?;
            let rep = report(&sc, &sdir)?;
            let stage = Stage::new(&sc, &sdir)?;
            done.insert(key.clone(), (sc, rep, stage));
        }
        let Some((sc, rep, stage)) = done.get_mut(&key) else {
            continue;
        };
        bodies.extend(rep.bodies.iter().map(|b| b.name.clone()));
        let hidden = |f: i32| {
            let over = |(j, u): (usize, &kiln_ir::seq::Strip)| {
                j != i && u.ch > t.ch && u.covers(f) && matches!(u.kind, StripKind::Scene { .. })
            };
            q.strips.iter().enumerate().any(over)
        };
        let clock = t.clock();
        let start = f64::from(sc.timeline.start);
        for g in a * STEPS..(b + 1) * STEPS {
            let f = f64::from(g) / f64::from(STEPS);
            if hidden(g.div_euclid(STEPS)) {
                continue;
            }
            let (x, y) = (
                start + clock.at(f),
                start + clock.at(f + 1.0 / f64::from(STEPS)),
            );
            let (lo, hi) = (x.min(y), x.max(y));
            for h in rep.hits.iter().filter(|h| h.frame >= lo && h.frame < hi) {
                let heard = |i: &usize| rep.bodies.get(*i).filter(|b| named(list, &b.name));
                // of two bodies that both count the lighter one rings; the floor is heard with what falls on it
                let mass = |b: &kiln_phys::BodyReport| if b.mass > 0.0 { b.mass } else { f64::MAX };
                let Some(body) = h
                    .bodies
                    .iter()
                    .filter_map(heard)
                    .min_by(|a, b| mass(a).total_cmp(&mass(b)))
                else {
                    continue;
                };
                let size = if body.mass > 0.0 {
                    (body.mass / 700.0).cbrt()
                } else {
                    1.0
                };
                let [d, side] = stage.heard(h.at, h.frame - start);
                let near = f64::from(s.near.max(0.01));
                let level =
                    (h.speed / LOUD).min(1.2) * (size / 0.3).powf(0.3).clamp(0.5, 1.5) * near
                        / near.max(d);
                let (l, r) = pan_gains((side * (d / near).min(1.0)) as f32);
                out.push(Strike {
                    at: f + (h.frame - x) / (y - x) / f64::from(STEPS),
                    gain: [level as f32 * l, level as f32 * r],
                    speed: h.speed,
                    kind: match s.kind.as_deref() {
                        Some(k) if k != "auto" => kiln_ir::seq::HIT_KINDS
                            .iter()
                            .find(|x| **x == k)
                            .copied()
                            .unwrap_or("wood"),
                        _ => kind_of(sc, &body.name),
                    },
                    size,
                    body: body.name.clone(),
                });
            }
        }
    }
    if out.is_empty() {
        let (msg, hint) = if done.is_empty() {
            (
                "no scene strip is on screen while it plays".into(),
                "its frames= must meet a `strip x scene=..`".into(),
            )
        } else if bodies.is_empty() {
            (
                "the scene has no `body` lines".into(),
                "e.g. body Ball active, body Floor passive".into(),
            )
        } else if !bodies.iter().any(|b| named(list, b)) {
            bodies.sort();
            bodies.dedup();
            bodies.truncate(12);
            (
                format!("no body '{list}'"),
                format!("bodies: {}", bodies.join(" ")),
            )
        } else {
            (
                format!("'{list}' hits nothing in these frames"),
                "kiln check <scene> says when bodies touch".into(),
            )
        };
        return Err(Error::new(
            "E_REF",
            format!("sound {}: {msg}", s.name),
            hint,
        ));
    }
    if out.len() > MOST {
        out.sort_by(|a, b| (b.gain[0] + b.gain[1]).total_cmp(&(a.gain[0] + a.gain[1])));
        out.truncate(MOST);
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    Ok(out)
}

/// How a thing rings when struck: base pitch of a 0.3 m piece (Hz), its partials (times the pitch, level, seconds to
/// -60 dB) and the click of the touch (level, seconds, brightness 0..1).
struct Ring {
    hz: f64,
    parts: &'static [(f64, f64, f64)],
    click: (f64, f64, f64),
}

/// Partials: a free bar (wood, metal), a plate (glass), damped lumps.
fn ring(kind: &str) -> Ring {
    let (hz, parts, click): (f64, &[(f64, f64, f64)], _) = match kind {
        "metal" => {
            let p = &[
                (1.0, 0.5, 1.6),
                (1.006, 0.3, 1.4),
                (2.76, 0.6, 1.1),
                (5.4, 0.45, 0.7),
                (8.93, 0.3, 0.4),
            ];
            (520.0, p, (0.25, 0.01, 0.9))
        }
        "glass" => (
            1300.0,
            &[
                (1.0, 0.7, 0.7),
                (2.32, 0.5, 0.5),
                (4.25, 0.35, 0.3),
                (6.63, 0.2, 0.2),
            ],
            (0.3, 0.008, 1.0),
        ),
        "stone" => (
            330.0,
            &[(1.0, 0.5, 0.09), (1.83, 0.45, 0.07), (3.1, 0.3, 0.05)],
            (0.8, 0.035, 0.6),
        ),
        "plastic" => (
            560.0,
            &[(1.0, 0.7, 0.14), (2.1, 0.4, 0.09), (3.7, 0.2, 0.06)],
            (0.4, 0.012, 0.7),
        ),
        "rubber" => (
            120.0,
            &[(1.0, 0.9, 0.22), (1.6, 0.3, 0.12)],
            (0.2, 0.02, 0.1),
        ),
        "soft" => (75.0, &[(1.0, 0.7, 0.16)], (0.6, 0.06, 0.05)),
        _ => (
            250.0,
            &[
                (1.0, 0.8, 0.26),
                (2.57, 0.45, 0.16),
                (4.6, 0.25, 0.1),
                (6.9, 0.12, 0.06),
            ],
            (0.5, 0.015, 0.4),
        ),
    };
    Ring { hz, parts, click }
}

/// The sound of one strike, mono, 48 kHz, about 0.7 at its loudest: a harder hit is brighter, a bigger thing deeper. The
/// same `seed` gives the same sound; another one a slightly different touch.
///
/// ```
/// let s = kiln_seq::hits::strike("wood", 0.3, 4.0, 1);
/// let peak = s.iter().fold(0f32, |a, x| a.max(x.abs()));
/// assert!((0.6..=0.75).contains(&peak) && s.len() < 48_000);
/// assert_eq!(s, kiln_seq::hits::strike("wood", 0.3, 4.0, 1));
/// ```
pub fn strike(kind: &str, size: f64, speed: f64, seed: u32) -> Vec<f32> {
    let r = ring(kind);
    let mut noise = seed.wrapping_mul(0x9E37_79B9) | 1;
    let mut rnd = move || {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        f64::from(noise) / f64::from(u32::MAX) * 2.0 - 1.0
    };
    let hz = r.hz * (0.3 / size.clamp(0.01, 5.0)).powf(0.7) * (1.0 + 0.03 * rnd());
    let hard = (speed / LOUD).clamp(0.02, 1.5);
    let rate = f64::from(RATE);
    let long = r.parts.iter().map(|p| p.2).fold(r.click.1, f64::max);
    let n = (long * rate) as usize;
    let mut out = vec![0f64; n];
    for (k, &(m, level, secs)) in r.parts.iter().enumerate() {
        let f = hz * m;
        if f > 0.45 * rate {
            continue;
        }
        // the touch excites the upper partials only when it is quick
        let level = level * hard.powf(0.35 * k as f64) * (1.0 + 0.25 * rnd());
        let (w, d) = (
            std::f64::consts::TAU * f / rate,
            0.001f64.powf(1.0 / (secs * rate)),
        );
        let (c, dd) = (2.0 * d * w.cos(), d * d);
        let (mut a, mut b) = (0.0, level * d * w.sin());
        for x in &mut out {
            *x += a;
            (a, b) = (b, c * b - dd * a);
        }
    }
    let (level, secs, bright) = r.click;
    let (d, soft) = (
        0.001f64.powf(1.0 / (secs * rate)),
        (0.05 + 0.9 * bright * hard.min(1.0)).min(1.0),
    );
    let (mut env, mut low) = (level, 0.0);
    for x in out.iter_mut().take((secs * rate) as usize) {
        low += (rnd() - low) * soft;
        *x += low * env;
        env *= d;
    }
    let peak = out.iter().fold(1e-9f64, |a, x| a.max(x.abs()));
    // the first sample is no click of its own
    out.iter()
        .enumerate()
        .map(|(i, x)| (x / peak * 0.7 * (i as f64 / 12.0).min(1.0)) as f32)
        .collect()
}

/// The strikes as one stereo track of `frames` timeline frames from frame `first`; `clip` is the file to play instead of
/// the built sound (48 kHz stereo), a little higher or lower each time.
pub fn track(v: &[Strike], clip: Option<&[f32]>, first: i32, frames: usize, fps: f32) -> Vec<f32> {
    let n = crate::audio::samples_for(frames, fps);
    let mut out = vec![0f32; n * 2];
    for (i, s) in v.iter().enumerate() {
        let seed = i as u32 + 1;
        let from = ((s.at - f64::from(first)) / f64::from(fps) * f64::from(RATE))
            .round()
            .max(0.0) as usize;
        let mono = match clip {
            None => strike(s.kind, s.size, s.speed, seed),
            Some(c) => {
                let step =
                    1.0 + 0.04 * (f64::from(seed.wrapping_mul(0x9E37_79B9) >> 16) / 32_768.0 - 1.0);
                let len = c.len() / 2;
                let at = |i: usize| {
                    c.get(2 * i)
                        .zip(c.get(2 * i + 1))
                        .map_or(0.0, |(l, r)| 0.5 * (l + r))
                };
                (0..(len as f64 / step) as usize)
                    .map(|k| {
                        let x = k as f64 * step;
                        at(x as usize) + (at(x as usize + 1) - at(x as usize)) * x.fract() as f32
                    })
                    .collect()
            }
        };
        for (o, x) in out.as_chunks_mut::<2>().0.iter_mut().skip(from).zip(&mono) {
            o[0] += x * s.gain[0];
            o[1] += x * s.gain[1];
        }
    }
    out
}

/// The track of the `hits=` sound `s`, as long as the sound.
pub fn sound(
    q: &Sequence,
    s: &Sound,
    own: Option<&Scene>,
    dir: &Path,
    fps: f32,
    clip: Option<&[f32]>,
) -> Result<Vec<f32>> {
    let v = strikes(q, s, own, dir)?;
    Ok(track(&v, clip, s.frames[0], s.len() as usize, fps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_kinds() {
        assert!(named("Ball, Box*", "Box.003") && named("*", "x") && !named("Ball", "Ball2"));
        let s = kiln_lang::parse(
            "kiln 1\nscene s\nmat Oak base=1,1,1\nmat a metal=1\nmat b rough=0.2\nmat c rough=0.8\nmesh m cube\n\
             obj One mesh=m mat=Oak\nobj Two mesh=m mat=a\nobj Three mesh=m mat=b\nobj RockA mesh=m mat=c\nobj X mesh=m\n",
        )
        .unwrap();
        let k = ["One", "Two", "Three", "RockA", "X"].map(|n| kind_of(&s, n));
        assert_eq!(k, ["wood", "metal", "plastic", "stone", "wood"]);
    }

    /// Seconds until the sound stays below 1/10 of its peak.
    fn rings(x: &[f32]) -> f64 {
        x.iter().rposition(|v| v.abs() > 0.07).unwrap_or(0) as f64 / f64::from(RATE)
    }

    /// Crossings of zero per second: a measure of how bright it is.
    fn pitch(x: &[f32]) -> f64 {
        x.windows(2).filter(|w| w[0] * w[1] < 0.0).count() as f64 / x.len() as f64
    }

    #[test]
    fn a_strike_sounds_like_its_stuff() {
        let s = |k: &str| strike(k, 0.3, 4.0, 1);
        let [metal, glass, wood, stone] = ["metal", "glass", "wood", "stone"].map(|k| rings(&s(k)));
        assert!(metal > 1.5 * glass && glass > 1.5 * wood && wood > 1.5 * stone);
        assert!(pitch(&s("glass")) > 3.0 * pitch(&s("rubber")));
        assert!(pitch(&strike("wood", 0.05, 4.0, 1)) > 1.5 * pitch(&strike("wood", 1.0, 4.0, 1)));
        assert!(pitch(&strike("metal", 0.3, 6.0, 1)) > pitch(&strike("metal", 0.3, 0.3, 1)));
        assert_ne!(strike("wood", 0.3, 4.0, 1), strike("wood", 0.3, 4.0, 2));
    }
}
