//! What can be turned. Search, text, errors and help read this table and nothing else: a new knob is one row here and one read
//! where the picture is made.
use crate::see::Harm;

/// Which part of the work gets cheaper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Trace,
    Poses,
    Denoise,
    Load,
    Write,
}

/// Where a value may change inside a film.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seam {
    /// At any frame.
    Free,
    /// Where stretches meet, see [`crate::steps`].
    Step,
    /// Only at a cut.
    Take,
}

/// What is known of a film before anything is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// `spp` stands in the scene, or in the call.
    pub spp_in_scene: bool,
    pub spp_in_call: bool,
    /// The film's own denoiser is on and there.
    pub denoised: bool,
    pub transparent: bool,
    pub layers: bool,
    pub audit: bool,
}

pub struct Knob {
    /// The key in `tune` lines, and on `render` where it exists there.
    pub word: &'static str,
    /// For the help.
    pub says: &'static str,
    /// What a hand may write.
    pub hand: [f32; 2],
    /// Dear to cheap, the first is plain. One value alone = not searched.
    pub steps: &'static [f32],
    pub saves: Stage,
    /// Share of that stage against plain, for a frame that wants so many poses.
    pub cost: fn(f32, u32, &Set) -> f64,
    /// Empty = the picture stays the same and needs no test.
    pub spoils: &'static [Harm],
    pub seam: Seam,
    /// Why it cannot be turned in this film, as an agent reads it.
    pub never: fn(&Facts) -> Option<&'static str>,
}

pub const KNOBS: &[Knob] = &[
    Knob {
        word: "spp",
        says: "samples of a pt frame",
        hand: [1.0, 1024.0],
        steps: &[64.0, 48.0, 32.0, 24.0, 16.0, 12.0, 8.0],
        saves: Stage::Trace,
        cost: |v, _, _| f64::from(v) / 64.0,
        spoils: &[Harm::Grain, Harm::Detail, Harm::Bright],
        seam: Seam::Step,
        never: |f| {
            if f.spp_in_call {
                Some("this call names spp")
            } else if f.spp_in_scene {
                Some("spp is written in the scene")
            } else if f.audit {
                Some("an audit takes all samples")
            } else if !f.denoised {
                Some("only films with denoise=oidn are tested, where it is installed")
            } else if f.transparent {
                Some("transparent pictures are not tested")
            } else if f.layers {
                Some("pictures with layers are not tested")
            } else {
                None
            }
        },
    },
    Knob {
        word: "poses",
        says: "moments in the open shutter, times what Kiln takes",
        hand: [0.25, 2.0],
        steps: &[1.0],
        saves: Stage::Poses,
        cost: |v, wanted, set| f64::from(poses(set.get("spp") as u32, wanted, v)) / f64::from(poses(64, wanted, 1.0).max(1)),
        spoils: &[Harm::Detail, Harm::Steps],
        seam: Seam::Step,
        never: |_| None,
    },
];

/// The knobs of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Set([f32; KNOBS.len()]);

impl Default for Set {
    fn default() -> Set {
        Set::plain()
    }
}

impl Set {
    pub fn plain() -> Set {
        Set(std::array::from_fn(|i| KNOBS[i].steps[0]))
    }

    /// The value of a knob of the table.
    pub fn get(&self, word: &str) -> f32 {
        place(word).map_or(f32::NAN, |i| self.0[i])
    }

    pub fn with(mut self, word: &str, v: f32) -> Set {
        if let Some(i) = place(word) {
            self.0[i] = v;
        }
        self
    }

    pub fn spp(&self) -> u32 {
        self.get("spp") as u32
    }

    /// Of each knob the dearer value.
    pub fn dearer(&self, o: &Set) -> Set {
        Set(std::array::from_fn(|i| self.0[i].max(o.0[i])))
    }

    /// As in a scene line: `spp=24 poses=1.5`. Samples always, the rest only where it is not plain.
    pub fn text(&self) -> String {
        let said = KNOBS.iter().zip(self.0).filter(|(k, v)| k.word == "spp" || *v != k.steps[0]);
        said.map(|(k, v)| format!("{}={v}", k.word)).collect::<Vec<_>>().join(" ")
    }

    /// One `word=value` onto it; the error says what is wrong.
    pub fn read(self, word: &str, value: &str) -> Result<Set, String> {
        let k = knob(word).ok_or_else(|| format!("tune has no {word}="))?;
        let v: f32 = value.parse().map_err(|_| format!("{word}={value} is no number"))?;
        if !(k.hand[0]..=k.hand[1]).contains(&v) {
            return Err(format!("{word}={value} is not from {} to {}", k.hand[0], k.hand[1]));
        }
        Ok(self.with(word, v))
    }
}

pub fn knob(word: &str) -> Option<&'static Knob> {
    KNOBS.iter().find(|k| k.word == word)
}

fn place(word: &str) -> Option<usize> {
    KNOBS.iter().position(|k| k.word == word)
}

/// Sample counts that may be chosen, few to many.
pub fn counts() -> impl Iterator<Item = u32> {
    KNOBS[0].steps.iter().rev().map(|v| *v as u32)
}

/// Poses that are drawn when `wanted` would be right for the motion: samples times a power of two. The largest that is not
/// over the wish, when it is at least three quarters of it and 16; else the next one above.
///
/// ```
/// use kiln_tune::knobs::poses;
/// assert_eq!([64, 48, 32, 24, 16, 12, 8].map(|n| poses(n, 64, 1.0)), [64, 48, 64, 48, 64, 48, 64]);
/// ```
pub fn poses(spp: u32, wanted: u32, times: f32) -> u32 {
    // whole percent, as the renderer takes it
    let (spp, wish) = (spp.max(1), (wanted * (100.0 * times).round() as u32).div_ceil(100).max(1));
    if wish <= spp {
        return wish;
    }
    let above = spp * wish.div_ceil(spp).next_power_of_two();
    let below = if above == wish { above } else { above / 2 };
    if 4 * below >= 3 * wish && below >= 16 {
        below
    } else {
        above
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_holds_together() {
        for (i, k) in KNOBS.iter().enumerate() {
            assert!(KNOBS[..i].iter().all(|o| o.word != k.word), "{} stands twice", k.word);
            assert!(k.word.bytes().all(|b| b.is_ascii_lowercase()) && k.says.split(' ').count() <= 12);
            assert!(k.steps.iter().all(|v| (k.hand[0]..=k.hand[1]).contains(v)));
            assert!(k.steps.windows(2).all(|s| (k.cost)(s[1], 64, &Set::plain()) < (k.cost)(s[0], 64, &Set::plain())));
        }
        let all = |i: u32| Facts {
            spp_in_scene: i & 1 > 0, spp_in_call: i & 2 > 0, denoised: i & 4 > 0, transparent: i & 8 > 0,
            layers: i & 16 > 0, audit: i & 32 > 0,
        };
        for why in (0..64).flat_map(|i| KNOBS.iter().filter_map(move |k| (k.never)(&all(i)))) {
            assert!(why.split(' ').count() <= 12 && !why.contains('?'), "{why}");
        }
        assert_eq!((KNOBS[0].never)(&all(4)), None);
    }

    #[test]
    fn poses_follow_the_samples() {
        let row = |wanted, times| [64, 48, 32, 24, 16, 12, 8].map(|n| poses(n, wanted, times));
        assert_eq!(row(64, 1.0), [64, 48, 64, 48, 64, 48, 64]);
        assert_eq!(row(64, 1.5), [128, 96, 128, 96, 128, 96, 128]);
        assert_eq!(row(32, 1.0), [32, 32, 32, 24, 32, 24, 32]);
        assert_eq!((poses(64, 1, 1.0), poses(1, 32, 1.0), poses(12, 13, 1.0), poses(64, 10, 1.1)), (1, 32, 24, 11));
    }

    #[test]
    fn sets_as_text() {
        let s = Set::plain().with("spp", 24.0).with("poses", 1.5);
        assert_eq!((s.text().as_str(), Set::plain().text().as_str()), ("spp=24 poses=1.5", "spp=64"));
        assert_eq!(Set::plain().read("spp", "24").and_then(|s| s.read("poses", "1.5")), Ok(s));
        assert_eq!(Set::plain().read("quality", "1").unwrap_err(), "tune has no quality=");
        assert!(Set::plain().read("poses", "32").is_err() && Set::plain().read("spp", "NaN").is_err() && Set::plain().read("spp", "many").is_err());
        assert_eq!(Set::plain().dearer(&s), Set::plain().with("poses", 1.5));
        assert!(counts().eq([8, 12, 16, 24, 32, 48, 64]));
    }

    /// Whoever changes a knob or a limit must raise the version, or old notebooks go on being used.
    #[test]
    fn a_new_table_has_a_new_version() {
        use crate::see::limit::*;
        let mut s: String = KNOBS.iter().map(|k| format!("{} {:?} {:?} {:?} {:?};", k.word, k.hand, k.steps, k.spoils, k.seam)).collect();
        s += &format!("{:?}", [LOST, WORST, MOVING, BRIGHT, STEPS]);
        assert_eq!((crate::TUNE_VERSION, crate::hash(s.as_bytes())), (2, VERSION_2), "{s}");
    }
    const VERSION_2: u64 = 7_181_986_894_145_618_223;
}
