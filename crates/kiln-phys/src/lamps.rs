//! Light from glowing particles onto the scene. Thousands of specks are gathered into a few point lights that follow
//! the brightest groups from frame to frame. They are baked as ordinary animated lights, so every renderer that knows
//! point lights shows them.
//!
//! A speck that faces the camera with area `A` and emission strength `glow` shines `glow * A` W/sr at it. A point light
//! of `P` watts shines `P / 4 pi`, so a group's light has `P = 4 pi * sum(glow * A * opacity)`. That is a round speck, which
//! looks the same from all sides. A card that lies in the scene by itself (`align=tumble|up`) shows half its area on average.
use crate::cloud::{unpack_look, unpack_rgb, FrameOut};
use kiln_ir::particles::{Align, Draw, Particles};
use serde::{Deserialize, Serialize};

/// Lights a glowing system gets when `lights=` does not say.
pub const AUTO: u32 = 3;
/// W at the brightest moment below which a system gets none by itself.
const FAINT: f32 = 1.0;
/// Only this many particles are looked at per frame, evenly picked.
const LOOK_AT: usize = 20_000;

/// One light in one frame: place, power in W, colour (largest channel 1).
pub type Lamp = [f32; 7];

/// The lights of a system over its frames.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lamps {
    /// Per frame, `count` lights.
    pub frames: Vec<Vec<Lamp>>,
    /// Typical radius of the groups, m.
    pub radius: f32,
}

/// Follows the groups while the system is simulated.
#[derive(Default)]
pub struct Gather {
    at: Vec<[f32; 3]>,
    out: Lamps,
    spread: Vec<f32>,
}

/// Area a particle shows on average, m².
fn area(p: &Particles, size: f32, speed: f32) -> f32 {
    use std::f32::consts::PI;
    // the soft rim leaves 0.3 of a disc and half of a ribbon's width; a line seen from all sides shows pi/4 of its length
    match p.draw {
        Draw::Dot => 0.3 * PI * size * size,
        Draw::Streak => 0.3 * PI * size * (0.5 * speed * p.stretch * PI / 4.0 + size),
        Draw::Trail => 0.33 * size * speed * p.trail * PI / 4.0 + 0.3 * PI * size * size,
        Draw::Card if matches!(p.align, Align::Tumble | Align::Up) => 0.15 * size * size,
        Draw::Card => 0.3 * size * size,
        Draw::Inst | Draw::Fog => 0.0,
    }
}

/// How many lights the system may have.
pub fn wanted(p: &Particles) -> usize {
    if p.draw == Draw::Inst || (p.glow[1] <= 0.0 && p.code.is_none() && p.rules.is_empty()) {
        return 0;
    }
    p.lights.unwrap_or(AUTO).min(16) as usize
}

fn far(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum()
}

impl Gather {
    pub fn frame(&mut self, p: &Particles, f: &FrameOut) {
        let n = wanted(p);
        if n == 0 {
            return;
        }
        let step = f.len().div_ceil(LOOK_AT).max(1);
        // (place, power, colour times power)
        let mut all: Vec<([f32; 3], f32, [f32; 3])> = vec![];
        for i in (0..f.len()).step_by(step) {
            let [o, g] = unpack_look(f.look[i]);
            if g * o <= 0.0 {
                continue;
            }
            let v = match &f.vel {
                Some(v) => (0..3).map(|a| v[a][i] * v[a][i]).sum::<f32>().sqrt(),
                None => 0.0,
            };
            let w = 4.0 * std::f32::consts::PI * g * o * area(p, f.size[i], v) * step as f32;
            let c = unpack_rgb(f.rgb[i]).map(|c| c * w);
            let w = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            if w > 0.0 && w.is_finite() && f.pos.iter().all(|x| x[i].is_finite()) {
                all.push(([f.pos[0][i], f.pos[1][i], f.pos[2][i]], w, c));
            }
        }
        let mut out = vec![[0.0f32; 7]; n];
        if all.is_empty() {
            for (o, a) in out.iter_mut().zip(&self.at) {
                o[..3].copy_from_slice(a);
            }
            self.out.frames.push(out);
            return;
        }
        // the groups of the last frame; missing ones start where the most light is far from the others
        let farthest = |at: &[[f32; 3]]| {
            let gain = |x: &([f32; 3], f32, [f32; 3])| {
                x.1 * at
                    .iter()
                    .map(|a| far(*a, x.0))
                    .fold(f32::MAX, f32::min)
                    .min(1e12)
            };
            let best = all.iter().max_by(|a, b| gain(a).total_cmp(&gain(b)));
            best.map_or([0.0; 3], |b| b.0)
        };
        while self.at.len() < n {
            let a = farthest(&self.at);
            self.at.push(a);
        }
        let mut sum = vec![[0.0f64; 8]; n];
        for _ in 0..4 {
            sum = vec![[0.0f64; 8]; n];
            for (x, w, c) in &all {
                let k = (0..n)
                    .min_by(|a, b| far(self.at[*a], *x).total_cmp(&far(self.at[*b], *x)))
                    .unwrap_or(0);
                let s = &mut sum[k];
                let w = *w as f64;
                (0..3).for_each(|a| s[a] += x[a] as f64 * w);
                s[3] += w;
                (0..3).for_each(|a| s[4 + a] += c[a] as f64);
            }
            for (at, s) in self.at.iter_mut().zip(&sum).filter(|(_, s)| s[3] > 0.0) {
                *at = std::array::from_fn(|a| (s[a] / s[3]) as f32);
            }
        }
        // one that lost its group moves on, dark for now
        for (k, _) in sum.iter().enumerate().filter(|(_, s)| s[3] <= 0.0) {
            self.at[k] = farthest(&self.at);
        }
        let (mut wide, mut total) = (0.0, 0.0);
        for (x, w, _) in &all {
            wide += w * self.at.iter().map(|a| far(*a, *x)).fold(f32::MAX, f32::min);
            total += w;
        }
        self.spread.push((wide / total).sqrt());
        for (o, (a, s)) in out.iter_mut().zip(self.at.iter().zip(&sum)) {
            o[..3].copy_from_slice(a);
            let top = s[4].max(s[5]).max(s[6]);
            if top > 0.0 {
                o[3] = top as f32;
                (0..3).for_each(|a| o[4 + a] = (s[4 + a] / top) as f32);
            }
        }
        self.out.frames.push(out);
    }

    /// The lights, or none when they would hardly be seen.
    pub fn done(mut self, p: &Particles) -> Lamps {
        let power = |f: &Vec<Lamp>| f.iter().map(|l| l[3]).sum::<f32>();
        let top = self.out.frames.iter().map(power).fold(0.0, f32::max);
        if top <= 0.0 || (p.lights.is_none() && top < FAINT) {
            return Lamps::default();
        }
        self.spread.sort_by(f32::total_cmp);
        let mid = self
            .spread
            .get(self.spread.len() / 2)
            .copied()
            .unwrap_or(0.0);
        self.out.radius = (0.5 * mid).clamp(0.01, 1.0);
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that lies in the scene by itself lights half as much as one that turns to every camera.
    #[test]
    fn a_tumbling_card_lights_by_half_its_area() {
        let of = |align| area(&Particles { draw: Draw::Card, align, ..Default::default() }, 0.1, 0.0);
        let faces = of(Particles::default().align);
        assert!((faces - 0.003).abs() < 1e-6, "{faces}");
        for a in [Align::Tumble, Align::Up] {
            assert!((of(a) - 0.5 * faces).abs() < 1e-6, "{a:?}");
        }
    }
}
