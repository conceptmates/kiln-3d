//! Seconds of a frame. Told to people and used to stop a test that runs away; never to choose, because the same frame takes
//! 13 % more or less on a busy card and the choice must not.
use crate::bench::Secs;
use crate::knobs::{poses, Set};

/// `rest + denoise + poses * pose + samples * sample`, in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Model {
    pub sample: f64,
    pub pose: f64,
    pub rest: f64,
    pub denoise: f64,
}

impl Model {
    /// From whole pictures with `spp` samples over `drawn` poses, and what finishing one takes.
    pub fn of(wholes: &[Secs], spp: u32, drawn: u32, finish: Secs) -> Model {
        let least = |f: fn(&Secs) -> f64| wholes.iter().map(f).fold(f64::MAX, f64::min);
        let trace = least(|s| s.trace);
        let other = (least(|s| s.wall) - trace).max(0.0);
        Model { sample: trace / f64::from(spp.max(1)), pose: other / f64::from(drawn.max(1)), rest: (finish.wall - finish.denoise).max(0.0), denoise: finish.denoise }
    }

    /// As the notebook keeps it.
    pub fn text(&self) -> String {
        format!("k={:.4} a={:.4} f={:.3} d={:.3}", self.sample, self.pose, self.rest, self.denoise)
    }

    /// From the words of [`Model::text`] in a line; `None` when it knows no seconds.
    pub fn read(line: &str) -> Option<Model> {
        let of = |k: &str| line.split(' ').find_map(|w| w.strip_prefix(k)?.parse::<f64>().ok());
        let m = Model { sample: of("k=")?, pose: of("a=")?, rest: of("f=")?, denoise: of("d=")? };
        (m.sample > 0.0).then_some(m)
    }

    /// A frame whose motion wants so many poses.
    pub fn secs(&self, set: &Set, wanted: u32) -> f64 {
        let p = poses(set.spp(), wanted, set.get("poses"));
        self.rest + self.denoise + f64::from(p) * self.pose + f64::from(set.spp()) * self.sample
    }

    /// A real frame took `t`. What is off by more than a tenth is set right, the rays and the rest each for itself: 8 samples say
    /// little about 64 when they are half of the time.
    pub fn learn(&mut self, set: &Set, wanted: u32, t: Secs) {
        let rays = f64::from(set.spp()) * self.sample;
        let by = |was: f64, now: f64| Some(now / was).filter(|f| f.is_finite() && *f > 0.0 && (f - 1.0).abs() > 0.1).unwrap_or(1.0);
        let (a, b) = (by(rays, t.trace), by(self.secs(set, wanted) - rays, t.wall - t.trace));
        *self = Model { sample: self.sample * a, pose: self.pose * b, rest: self.rest * b, denoise: self.denoise * b };
    }

    /// All of it `f` times as long.
    pub fn times(&self, f: f64) -> Model {
        Model { sample: self.sample * f, pose: self.pose * f, rest: self.rest * f, denoise: self.denoise * f }
    }
}

/// `4.4`, `14`, `0.31`.
pub fn short(secs: f64) -> String {
    match secs {
        s if s >= 9.95 => format!("{s:.0}"),
        s if s >= 0.995 => format!("{s:.1}"),
        s => format!("{s:.2}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_of_a_frame() {
        let s = |wall, trace, denoise| Secs { wall, trace, denoise };
        let mut m = Model::of(&[s(2.5, 1.6, 0.0), s(2.9, 1.7, 0.0)], 8, 64, s(0.8, 0.0, 0.5));
        let plain = m.secs(&Set::plain(), 64);
        assert!((plain - (0.8 + 0.9 + 64.0 * 0.2)).abs() < 1e-9, "{plain}");
        assert!(m.secs(&Set::plain().with("spp", 12.0), 64) < 0.3 * plain);
        m.learn(&Set::plain(), 64, s(plain * 1.05, 12.8 * 1.05, 0.5));
        assert_eq!(m.secs(&Set::plain(), 64), plain);
        // a slow first picture: the rays are as they were
        let few = Set::plain().with("spp", 8.0);
        let mut slow = m;
        slow.learn(&few, 64, s(8.0, 1.6, 0.5));
        assert!((slow.secs(&few, 64) - 8.0).abs() < 1e-9 && (slow.secs(&Set::plain(), 64) - (6.4 + 12.8)).abs() < 1e-9);
        m.learn(&Set::plain(), 64, s(plain * 1.5, 12.8 * 1.5, 0.5));
        assert!((m.secs(&Set::plain(), 64) / plain - 1.5).abs() < 1e-9);
        let back = Model::read(&format!("rtx3050 vulkan build=3f2a {}", m.text())).unwrap();
        assert!((back.secs(&Set::plain(), 64) / m.secs(&Set::plain(), 64) - 1.0).abs() < 0.01);
        assert_eq!((Model::read(&Model::default().text()), Model::read("rtx3050 k=0.1")), (None, None));
        // written, read and written again they stay as they are
        for (n, t) in [(14.04, "14"), (9.96, "10"), (4.44, "4.4"), (0.996, "1.0"), (0.314, "0.31")] {
            assert_eq!((short(n).as_str(), short(t.parse().unwrap()).as_str()), (t, t));
        }
    }
}
