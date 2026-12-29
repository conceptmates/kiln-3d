//! Water: the open sea and the big waves on it (`water` / `wave` lines). Plain data; `kiln-water` makes the surface.
use serde::{Deserialize, Serialize};

/// Colour of a water body: what it takes from the light and what it scatters back, per metre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Clear {
    /// Warm, clean sea over a bright ground: turquoise where it is thin.
    #[default]
    Tropical,
    /// Deep blue open ocean.
    Ocean,
    /// Cold coastal sea with plankton.
    Green,
    /// River or harbour water with mud in it.
    Muddy,
}

impl Clear {
    pub const NAMES: [&'static str; 4] = ["tropical", "ocean", "green", "muddy"];
    pub const ALL: [Clear; 4] = [Clear::Tropical, Clear::Ocean, Clear::Green, Clear::Muddy];

    /// Absorbed and scattered light per metre (linear RGB).
    ///
    /// ```
    /// let (a, s) = kiln_ir::water::Clear::Ocean.medium();
    /// assert!(a[0] > a[2] && s[2] >= s[0]); // red is lost first
    /// ```
    pub fn medium(self) -> ([f32; 3], [f32; 3]) {
        match self {
            Clear::Tropical => ([0.42, 0.050, 0.047], [0.020, 0.052, 0.050]),
            Clear::Ocean => ([0.40, 0.065, 0.030], [0.006, 0.014, 0.020]),
            Clear::Green => ([0.45, 0.090, 0.150], [0.030, 0.055, 0.045]),
            Clear::Muddy => ([0.70, 0.90, 1.60], [0.60, 0.50, 0.35]),
        }
    }
}

/// A sea: `water Sea wind=8 dir=90`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Water {
    /// Wind 10 m up, m/s.
    pub wind: f32,
    /// Where the waves go, radians from +x towards +y.
    pub dir: f32,
    /// Kilometres of water the wind has blown over.
    pub fetch: f32,
    /// Depth in metres (shallow water makes lower, slower waves).
    pub depth: f32,
    /// Sharpness of the crests, 1 = natural.
    pub chop: f32,
    /// Height of the calm surface.
    pub level: f32,
    pub color: Clear,
    /// Own values instead of `color`: absorbed and scattered light per metre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorb: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scatter: Option<[f32; 3]>,
    /// Fineness of the mesh, 1 = about 0.8 million points.
    pub detail: f32,
    pub seed: u32,
    /// The big waves on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waves: Vec<Wave>,
    /// The things that lie on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floats: Vec<Float>,
}

impl Default for Water {
    fn default() -> Self {
        Water {
            wind: 8.0,
            dir: 0.0,
            fetch: 100.0,
            depth: 100.0,
            chop: 1.0,
            level: 0.0,
            color: Clear::Tropical,
            absorb: None,
            scatter: None,
            detail: 1.0,
            seed: 0,
            waves: vec![],
            floats: vec![],
        }
    }
}

fn one() -> f32 {
    1.0
}

/// A big wave that rises, curls over and breaks along its crest: `wave Sea height=6 peel=9`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    /// Trough to crest, metres.
    pub height: f32,
    /// Speed of travel, m/s; `None` = natural for its height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    /// Where it goes, radians from +x towards +y; `None` = as the wind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<f32>,
    /// Speed of the break along the crest, m/s, to the left of its way; negative = to the right.
    pub peel: f32,
    /// 0 = the crest tumbles down the face, 1 = it closes to a tube.
    pub tube: f32,
    /// Where its crest is at `time`, and where the lip starts to fall then.
    pub at: [f32; 2],
    /// Seconds from the start of the scene.
    pub time: f32,
    /// Length of the crest, metres.
    pub width: f32,
    /// White water on it: 0 = none, 1 = natural.
    #[serde(default = "one")]
    pub foam: f32,
    /// Drops and mist in the air: 0 = none, 1 = natural.
    #[serde(default = "one")]
    pub spray: f32,
    pub seed: u32,
}

impl Default for Wave {
    fn default() -> Self {
        Wave {
            height: 5.0,
            speed: None,
            dir: None,
            peel: 9.0,
            tube: 1.0,
            at: [0.0; 2],
            time: 0.0,
            width: 400.0,
            foam: 1.0,
            spray: 1.0,
            seed: 0,
        }
    }
}

/// Values at frames, in between straight lines; one pair = always this.
pub type Keys = Vec<[f32; 2]>;

/// A thing on the water: `float Boat on=Sea`, or a rider on a big wave: `float Board on=Sea ahead=9 up=0.4`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Float {
    pub obj: crate::Id,
    /// Rides this big wave, 0 = the first; `None` = lies where its own place is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<u32>,
    /// Metres along the crest from the break.
    pub ahead: Keys,
    /// Part of the way up the face, 0 = trough, 1 = top.
    pub up: Keys,
    /// Metres above the surface.
    pub lift: f32,
    /// How far it leans with the water, 0 = upright, 1 = flat on it.
    pub tilt: f32,
    /// Turned around its own up, radians.
    pub turn: f32,
    /// Its length, metres: waves shorter than that do not move it.
    pub size: f32,
    /// Its width, metres; `None` = 0.3 of its length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wide: Option<f32>,
    /// Foam, waves and drops it makes as it goes through the water, 0 = none.
    #[serde(default = "one")]
    pub wake: f32,
    /// Its keys are in the scene already; only its wake is left to make. Never part of a file.
    #[serde(skip)]
    pub keyed: bool,
}

impl Float {
    /// The value at `frame`: a smooth curve through the keys that never leaves the range of the two around it. It rests at a
    /// key where it turns back.
    ///
    /// ```
    /// use kiln_ir::water::Float;
    /// let k = vec![[0.0, 1.0], [10.0, 3.0]];
    /// assert_eq!((Float::at(&k, -5.0), Float::at(&k, 5.0), Float::at(&k, 99.0)), (1.0, 2.0, 3.0));
    /// // up and down again: slow around the top
    /// let k = vec![[0.0, 0.0], [10.0, 1.0], [20.0, 0.0]];
    /// let v = [9.0, 10.0, 11.0].map(|f| Float::at(&k, f));
    /// assert!(v[1] == 1.0 && v[0] > 0.96 && v[2] > 0.96 && v[0] < 1.0 && v[2] < 1.0);
    /// ```
    pub fn at(keys: &Keys, frame: f32) -> f32 {
        let i = keys.partition_point(|k| k[0] <= frame);
        let (a, b) = match (i.checked_sub(1).and_then(|i| keys.get(i)), keys.get(i)) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) | (None, Some(a)) => return a[1],
            _ => return 0.0,
        };
        let slope =
            |j: usize| (keys[j + 1][1] - keys[j][1]) / (keys[j + 1][0] - keys[j][0]).max(1e-6);
        // at a key between two others: none where it turns, else the harmonic mean (Fritsch and Butland 1984)
        let at = |j: usize| match (
            j.checked_sub(1).map(slope),
            (j + 1 < keys.len()).then(|| slope(j)),
        ) {
            (Some(l), Some(r)) if l * r <= 0.0 => 0.0,
            (Some(l), Some(r)) => 2.0 * l * r / (l + r),
            (Some(s), None) | (None, Some(s)) => s,
            _ => 0.0,
        };
        let (w, x) = (b[0] - a[0], (frame - a[0]) / (b[0] - a[0]));
        let (p, q) = (at(i - 1) * w, at(i) * w);
        let d = b[1] - a[1];
        a[1] + x * (p + x * (3.0 * d - 2.0 * p - q + x * (p + q - 2.0 * d)))
    }
}

impl Default for Float {
    fn default() -> Self {
        Float {
            obj: crate::Id(0),
            wave: None,
            ahead: vec![[0.0, 8.0]],
            up: vec![[0.0, 0.4]],
            lift: 0.0,
            tilt: 1.0,
            turn: 0.0,
            size: 2.0,
            wide: None,
            wake: 1.0,
            keyed: false,
        }
    }
}
