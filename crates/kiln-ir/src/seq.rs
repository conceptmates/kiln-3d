//! Sequencer IR: strips on channels, sound strips and transitions (the video editor, PLAN §3).
//!
//! Frames are timeline frames, inclusive ranges (`frames=1..60` is 60 frames). Channels are
//! 1-based; a higher channel draws over a lower one. Colours are display sRGB 0..1 (like an image
//! editor and Blender's sequencer), not the scene-linear colours of 3D materials.
//!
//! ```
//! use kiln_ir::seq::*;
//! let mut s = Strip::new("c1", StripKind::Color { color: [0.0, 0.0, 0.0, 1.0] }, [1, 30]);
//! s.tin = Transition::new(TransKind::Cross, 6);
//! assert_eq!(s.len(), 30);
//! assert_eq!(Keyed::Keys(vec![(0, 0.0), (10, 1.0)]).at(5.0), 0.5);
//! ```
use serde::{Deserialize, Serialize};

/// A sequence: optional header overrides plus strips and sound strips.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sequence {
    /// Frame rate (default: the scene timeline's, else 30).
    pub fps: Option<f32>,
    /// Output size (default: the scene's render size × pct, else 1920×1080).
    pub res: Option<[u32; 2]>,
    /// Output frame range, inclusive (default: first..last strip or sound frame).
    pub frames: Option<[i32; 2]>,
    /// Background colour under channel 1 (default opaque black).
    pub bg: Option<[f32; 4]>,
    /// Loudness the mix is brought to, LUFS (EBU R128 / BS.1770 integrated), e.g. -14.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness: Option<f32>,
    /// Limiter ceiling of the mix, dBTP (true peak); -1 when only `loudness` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak: Option<f32>,
    pub strips: Vec<Strip>,
    pub sounds: Vec<Sound>,
}

impl Sequence {
    /// The clock a sound runs on: its own, or the one of the strip it follows (then in the strip's source frames).
    pub fn sound_clock<'a>(&'a self, s: &'a Sound) -> Clock<'a> {
        let strip = s
            .follow
            .as_ref()
            .and_then(|n| self.strips.iter().find(|t| t.name == *n));
        match strip {
            Some(t) => Clock {
                to: t.frames[1] as f64 + 1.0,
                ..t.clock()
            },
            None => s.clock(),
        }
    }

    /// `true` when there are no strips, no sounds and no header.
    pub fn is_empty(&self) -> bool {
        *self == Sequence::default()
    }

    /// First and last frame: the header range, else the union of strips and sounds.
    ///
    /// ```
    /// use kiln_ir::seq::*;
    /// let mut q = Sequence::default();
    /// q.strips.push(Strip::new("a", StripKind::Color { color: [1.0; 4] }, [5, 20]));
    /// q.sounds.push(Sound::new("m", "m.wav", [1, 10]));
    /// assert_eq!(q.range(), Some([1, 20]));
    /// ```
    pub fn range(&self) -> Option<[i32; 2]> {
        if self.frames.is_some() {
            return self.frames;
        }
        let r = self
            .strips
            .iter()
            .map(|s| s.frames)
            .chain(self.sounds.iter().map(|s| s.frames));
        r.fold(None, |acc: Option<[i32; 2]>, f| {
            Some(match acc {
                None => f,
                Some(a) => [a[0].min(f[0]), a[1].max(f[1])],
            })
        })
    }

    /// Strip or sound by name.
    pub fn find(&self, name: &str) -> Option<Item<'_>> {
        self.strips
            .iter()
            .find(|s| s.name == name)
            .map(Item::Strip)
            .or_else(|| self.sounds.iter().find(|s| s.name == name).map(Item::Sound))
    }
}

/// A strip or a sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    Strip(&'a Strip),
    Sound(&'a Sound),
}

/// What a strip shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "type")]
pub enum StripKind {
    /// A shot of a scene: `scene` is the scene name in this file, or a `.kiln` path; `cam` picks a
    /// camera (default: the scene's active camera).
    Scene { scene: String, cam: Option<String> },
    /// A still image (PNG, JPEG, ...).
    Image { file: String },
    /// An image sequence: `#` runs are the zero-padded index (`f_####.png`), else a directory of
    /// images in name order.
    Images { pattern: String },
    /// A movie file (any format ffmpeg decodes).
    Movie { file: String },
    /// A solid colour filling the frame.
    Color { color: [f32; 4] },
    /// A line of text. `font`: a font file or family name (default: a sans font found on the
    /// system); `size`: font size (em) in output pixels; `pos`: text centre in 0..1 frame units
    /// (0,0 = top left).
    Text {
        text: String,
        font: Option<String>,
        size: f32,
        color: [f32; 4],
        pos: [f32; 2],
    },
    /// An adjustment layer: grades everything below it (`gain` × colour + `lift`, `sat`
    /// saturation).
    Adjust { gain: f32, lift: f32, sat: f32 },
}

impl StripKind {
    /// Type word (`scene`, `image`, `images`, `movie`, `color`, `text`, `adjust`).
    pub fn word(&self) -> &'static str {
        match self {
            StripKind::Scene { .. } => "scene",
            StripKind::Image { .. } => "image",
            StripKind::Images { .. } => "images",
            StripKind::Movie { .. } => "movie",
            StripKind::Color { .. } => "color",
            StripKind::Text { .. } => "text",
            StripKind::Adjust { .. } => "adjust",
        }
    }
}

/// Text defaults.
pub const TEXT_SIZE: f32 = 96.0;
pub const TEXT_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const TEXT_POS: [f32; 2] = [0.5, 0.5];

/// How a strip combines with the channels below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Blend {
    /// Alpha over.
    #[default]
    Over,
    Add,
    /// Multiply.
    Mul,
}

impl Blend {
    pub const NAMES: [&'static str; 3] = ["over", "add", "mul"];
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
    /// Parse a name (`alpha`/`alpha_over`, `multiply` accepted).
    pub fn parse(s: &str) -> Option<Blend> {
        Some(match s {
            "over" | "alpha" | "alpha_over" => Blend::Over,
            "add" => Blend::Add,
            "mul" | "multiply" => Blend::Mul,
            _ => return None,
        })
    }
}

/// Wipe direction: the edge moves this way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WipeDir {
    #[default]
    Right,
    Left,
    Up,
    Down,
}

/// Transition kind at a strip's head (`in`) or tail (`out`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransKind {
    /// Hard cut (no transition).
    #[default]
    Cut,
    /// Crossfade with what is below (opacity ramp): `fade_in` / `fade_out`.
    Cross,
    /// Wipe: a moving edge reveals (in) or hides (out) the strip.
    Wipe(WipeDir),
    /// Fade from black (in) / to black (out).
    Black,
}

impl TransKind {
    /// Text name (`cut`, `cross`, `wipe`, `wipe_left`, `wipe_up`, `wipe_down`, `black`).
    pub fn name(self) -> &'static str {
        match self {
            TransKind::Cut => "cut",
            TransKind::Cross => "cross",
            TransKind::Wipe(WipeDir::Right) => "wipe",
            TransKind::Wipe(WipeDir::Left) => "wipe_left",
            TransKind::Wipe(WipeDir::Up) => "wipe_up",
            TransKind::Wipe(WipeDir::Down) => "wipe_down",
            TransKind::Black => "black",
        }
    }
    pub const NAMES: [&'static str; 7] = [
        "cut",
        "cross",
        "wipe",
        "wipe_left",
        "wipe_up",
        "wipe_down",
        "black",
    ];
    /// Parse a name (`crossfade`, `dissolve`, `fade`, `wipe_right` accepted).
    pub fn parse(s: &str) -> Option<TransKind> {
        Some(match s {
            "cut" => TransKind::Cut,
            "cross" | "crossfade" | "dissolve" | "fade" => TransKind::Cross,
            "wipe" | "wipe_right" => TransKind::Wipe(WipeDir::Right),
            "wipe_left" => TransKind::Wipe(WipeDir::Left),
            "wipe_up" => TransKind::Wipe(WipeDir::Up),
            "wipe_down" => TransKind::Wipe(WipeDir::Down),
            "black" | "fade_black" => TransKind::Black,
            _ => return None,
        })
    }
}

/// A transition and its length in frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransKind,
    pub frames: u32,
}

impl Transition {
    pub fn new(kind: TransKind, frames: u32) -> Transition {
        Transition { kind, frames }
    }
    /// `true` for a cut (or a zero-length transition).
    pub fn is_cut(self) -> bool {
        self.kind == TransKind::Cut || self.frames == 0
    }
}

/// A value that is constant or keyed: `(frame, value)` keys on timeline frames, linear between
/// keys, held outside them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Keyed {
    Const(f32),
    Keys(Vec<(i32, f32)>),
}

impl Keyed {
    /// Value at a (fractional) timeline frame.
    ///
    /// ```
    /// use kiln_ir::seq::Keyed;
    /// let k = Keyed::Keys(vec![(10, 1.0), (20, 0.0)]);
    /// assert_eq!((k.at(0.0), k.at(15.0), k.at(99.0)), (1.0, 0.5, 0.0));
    /// assert_eq!(Keyed::Const(0.8).at(3.0), 0.8);
    /// ```
    pub fn at(&self, f: f64) -> f32 {
        self.at64(f) as f32
    }

    /// [`Keyed::at`] without the rounding to `f32` (frame numbers).
    pub fn at64(&self, f: f64) -> f64 {
        match self {
            Keyed::Const(v) => *v as f64,
            Keyed::Keys(k) => {
                let Some(first) = k.first() else { return 0.0 };
                if f <= first.0 as f64 {
                    return first.1 as f64;
                }
                for w in k.windows(2) {
                    let (a, b) = (w[0], w[1]);
                    if f <= b.0 as f64 {
                        let span = (b.0 - a.0) as f64;
                        let t = if span > 0.0 {
                            (f - a.0 as f64) / span
                        } else {
                            1.0
                        };
                        return a.1 as f64 + (b.1 - a.1) as f64 * t;
                    }
                }
                k[k.len() - 1].1 as f64
            }
        }
    }

    /// `true` if this is the constant `v`.
    pub fn is(&self, v: f32) -> bool {
        matches!(self, Keyed::Const(c) if *c == v)
    }
}

/// Keyed time of a clip, instead of a constant `speed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Remap {
    /// Speed keys (source frames per timeline frame) on timeline frames: 0 holds, below 0 runs backwards.
    Speed(Vec<(i32, f32)>),
    /// The source frame shown, constant (a freeze frame) or keyed on timeline frames. Replaces `trim`.
    Time(Keyed),
}

/// Area under linear keys from the first key to `x` (values held outside the keys).
fn area(k: &[(i32, f32)], x: f64) -> f64 {
    let Some(first) = k.first() else { return 0.0 };
    let (mut t, mut v, mut sum) = (first.0 as f64, first.1 as f64, 0.0);
    if x <= t {
        return (x - t) * v;
    }
    for &(b, w) in &k[1..] {
        let (b, w) = (b as f64, w as f64);
        if x <= b {
            let at = v + (w - v) * (x - t) / (b - t);
            return sum + (x - t) * (v + at) * 0.5;
        }
        sum += (b - t) * (v + w) * 0.5;
        (t, v) = (b, w);
    }
    sum + (x - t) * v
}

/// The one place that maps timeline time to source time: pictures, sounds, motion blur and the checks all ask it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock<'a> {
    /// First timeline frame, and the time reverse counts back from (a strip's last frame; a sound's end).
    pub from: f64,
    pub to: f64,
    pub trim: i32,
    pub speed: f32,
    pub remap: Option<&'a Remap>,
    pub reverse: bool,
}

impl Clock<'_> {
    /// Source frame (from the source's first frame) at a (fractional) timeline frame.
    ///
    /// ```
    /// use kiln_ir::seq::*;
    /// let mut s = Strip::new("m", StripKind::Movie { file: "a.mp4".into() }, [1, 41]);
    /// // from full speed to a stop in 20 frames: half the distance
    /// s.remap = Some(Remap::Speed(vec![(1, 1.0), (21, 0.0)]));
    /// assert_eq!(s.clock().at(21.0), 10.0);
    /// assert_eq!(s.clock().at(41.0), 10.0);
    /// ```
    pub fn at(&self, f: f64) -> f64 {
        if self.reverse {
            self.forward(self.from) + self.forward(self.to) - self.forward(f)
        } else {
            self.forward(f)
        }
    }

    fn forward(&self, f: f64) -> f64 {
        // whole frames stay whole: key values are f32, the sums are rounded to 1/10000 frame
        let r = |v: f64| (v * 1e4).round() / 1e4;
        match self.remap {
            None => self.trim as f64 + (f - self.from) * self.speed as f64,
            Some(Remap::Speed(k)) => self.trim as f64 + r(area(k, f) - area(k, self.from)),
            Some(Remap::Time(k)) => r(k.at64(f)),
        }
    }

    /// Source frames per timeline frame around `f`, over a 180 degree shutter inside the clip (0 = held, below 0 =
    /// backwards).
    pub fn rate(&self, f: f64) -> f64 {
        if self.remap.is_none() {
            let v = self.speed as f64;
            return if self.reverse { -v } else { v };
        }
        let (a, b) = ((f - 0.25).max(self.from), (f + 0.25).min(self.to));
        if b <= a {
            return 0.0;
        }
        (self.at(b) - self.at(a)) / (b - a)
    }

    /// Lowest and highest source frame shown on the whole timeline frames `frames`.
    pub fn span(&self, frames: [i32; 2]) -> [f64; 2] {
        let first = self.at(frames[0] as f64);
        (frames[0]..=frames[1]).fold([first; 2], |s, f| {
            let v = self.at(f as f64);
            [s[0].min(v), s[1].max(v)]
        })
    }

    /// `true` if the clip just runs at one speed, forwards.
    pub fn is_plain(&self) -> bool {
        self.remap.is_none() && !self.reverse
    }
}

/// A picture strip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Strip {
    pub name: String,
    pub kind: StripKind,
    /// Timeline frames it occupies, inclusive.
    pub frames: [i32; 2],
    /// Channel, 1-based; higher draws on top.
    pub ch: u32,
    /// Source in-point: source frames skipped at the head (default 0).
    pub trim: i32,
    /// Source frames per timeline frame (default 1).
    pub speed: f32,
    /// Speed keys or a time remap; then `speed` is not used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remap: Option<Remap>,
    /// Play the same part of the source backwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// Opacity 0..1, constant or keyed.
    pub opacity: Keyed,
    pub blend: Blend,
    /// Image translation in output pixels (x right, y down).
    pub offset: [f32; 2],
    /// Image scale on top of fit-to-frame (default 1).
    pub scale: f32,
    /// Head and tail transitions.
    pub tin: Transition,
    pub tout: Transition,
}

impl Strip {
    /// A strip with default settings on channel 1.
    pub fn new(name: &str, kind: StripKind, frames: [i32; 2]) -> Strip {
        Strip {
            name: name.into(),
            kind,
            frames,
            ch: 1,
            trim: 0,
            speed: 1.0,
            remap: None,
            reverse: false,
            opacity: Keyed::Const(1.0),
            blend: Blend::Over,
            offset: [0.0, 0.0],
            scale: 1.0,
            tin: Transition::default(),
            tout: Transition::default(),
        }
    }

    /// Length in frames.
    pub fn len(&self) -> u32 {
        (self.frames[1] - self.frames[0] + 1).max(0) as u32
    }

    /// `true` for a zero-length strip.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `true` if the strip shows on timeline frame `f`.
    pub fn covers(&self, f: i32) -> bool {
        f >= self.frames[0] && f <= self.frames[1]
    }

    /// Source frame (from the source's first frame) shown at timeline frame `f`.
    ///
    /// ```
    /// use kiln_ir::seq::*;
    /// let mut s = Strip::new("m", StripKind::Movie { file: "a.mp4".into() }, [10, 40]);
    /// s.trim = 5;
    /// s.speed = 2.0;
    /// assert_eq!(s.source_frame(10), 5.0);
    /// assert_eq!(s.source_frame(12), 9.0);
    /// ```
    pub fn source_frame(&self, f: i32) -> f64 {
        self.clock().at(f as f64)
    }

    /// How the strip's time runs.
    pub fn clock(&self) -> Clock<'_> {
        Clock {
            from: self.frames[0] as f64,
            to: self.frames[1] as f64,
            trim: self.trim,
            speed: self.speed,
            remap: self.remap.as_ref(),
            reverse: self.reverse,
        }
    }
}

/// What the hits of a `sound hits=` can sound like without a file.
pub const HIT_KINDS: [&str; 8] = [
    "auto", "wood", "metal", "glass", "stone", "plastic", "rubber", "soft",
];

fn near() -> f32 {
    2.0
}

fn is_near(v: &f32) -> bool {
    *v == near()
}

/// `x,y,z` as a point; a name is none.
///
/// ```
/// use kiln_ir::seq::point;
/// assert_eq!(point("3,0,-1.5"), Some([3.0, 0.0, -1.5]));
/// assert!(point("Car").is_none() && point("1,2").is_none() && point("1,2,nan").is_none());
/// ```
pub fn point(s: &str) -> Option<[f64; 3]> {
    let v: Vec<f64> = s
        .split(',')
        .map(|x| x.trim().parse().ok())
        .collect::<Option<_>>()?;
    let p: [f64; 3] = v.try_into().ok()?;
    p.iter().all(|x| x.is_finite()).then_some(p)
}

/// What a sound can take from an object of the scene on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    /// Metres per second as seen: slowed time slows it, a hold is 0.
    Speed,
    /// Height of its origin above the ground plane, m.
    Height,
    /// Distance from the camera, m.
    Dist,
    /// Where the camera hears it: -1 fully left, 0 ahead, behind or above, 1 fully right.
    Side,
}

impl Motion {
    pub const NAMES: [&'static str; 4] = ["speed", "height", "dist", "side"];
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
    pub fn parse(s: &str) -> Option<Motion> {
        Some(match s {
            "speed" => Motion::Speed,
            "height" => Motion::Height,
            "dist" | "distance" => Motion::Dist,
            "side" => Motion::Side,
            _ => return None,
        })
    }
}

/// A sound setting read off a moving object: `keys` are (motion value, setting), linear between, held outside.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    /// Object (or camera) name in the scene of the strip on screen.
    pub obj: String,
    pub what: Motion,
    pub keys: Vec<(f32, f32)>,
}

impl Drive {
    /// The setting at motion value `x`.
    ///
    /// ```
    /// use kiln_ir::seq::{Drive, Motion};
    /// let d = Drive { obj: "Car".into(), what: Motion::Speed, keys: vec![(0.0, 0.2), (20.0, 1.0)] };
    /// assert_eq!((d.at(-5.0), d.at(10.0), d.at(99.0)), (0.2, 0.6, 1.0));
    /// ```
    pub fn at(&self, x: f32) -> f32 {
        let Some(first) = self.keys.first() else {
            return 1.0;
        };
        if x <= first.0 {
            return first.1;
        }
        for w in self.keys.windows(2) {
            let ((a, va), (b, vb)) = (w[0], w[1]);
            if x <= b {
                return va + (vb - va) * (x - a) / (b - a).max(1e-9);
            }
        }
        self.keys[self.keys.len() - 1].1
    }
}

/// A sound strip, mixed to stereo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    pub name: String,
    /// Audio file (wav, flac, mp3, ogg, or a movie's audio).
    pub file: String,
    /// Timeline frames, inclusive.
    pub frames: [i32; 2],
    /// Source in-point in timeline frames.
    pub trim: i32,
    /// Playback rate (pitch follows, like Blender's sound strip speed).
    pub speed: f32,
    /// Speed keys or a time remap; then `speed` is not used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remap: Option<Remap>,
    /// Play the same part of the sound backwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// Take the time (trim, speed, remap, reverse) from this strip, so sound and picture stay together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
    /// Change the speed without changing the pitch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_pitch: bool,
    /// Pitch factor, constant or keyed (2 = an octave up). The file runs that much faster too, like a tape; with
    /// `keep_pitch` only the pitch changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<Keyed>,
    /// Low-pass cutoff in Hz, constant or keyed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowpass: Option<Keyed>,
    /// Repeat the file (the seam is crossfaded).
    #[serde(default, rename = "loop", skip_serializing_if = "std::ops::Not::not")]
    pub looped: bool,
    /// Factors on `vol` and `pitch`, and the low-pass cutoff (the lower of the two holds), from an object's motion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vol_from: Option<Drive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch_from: Option<Drive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowpass_from: Option<Drive>,
    /// The place it comes from, heard from the camera: an object (or camera) of the scene on screen, or `x,y,z`. It
    /// pans, and gets quieter with the distance beyond `near`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Plays once for every hit of these physics bodies (`Ball,Box*`), at its moment and place, as loud as it is fast.
    /// `file` is the hit; without one it is built from `kind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hits: Option<String>,
    /// What a built hit sounds like, one of [`HIT_KINDS`]; `None` = by the material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Metres within which a sound with `at` or `hits` has its full level; at twice that it is half as loud (-6 dB).
    #[serde(default = "near", skip_serializing_if = "is_near")]
    pub near: f32,
    /// Volume (linear gain), constant or keyed.
    pub vol: Keyed,
    /// Pan -1 (left) .. 1 (right), constant or keyed.
    pub pan: Keyed,
    /// Linear fade in / out lengths in frames.
    pub fade_in: u32,
    pub fade_out: u32,
}

impl Sound {
    pub fn new(name: &str, file: &str, frames: [i32; 2]) -> Sound {
        Sound {
            name: name.into(),
            file: file.into(),
            frames,
            trim: 0,
            speed: 1.0,
            remap: None,
            reverse: false,
            follow: None,
            keep_pitch: false,
            pitch: None,
            lowpass: None,
            looped: false,
            vol_from: None,
            pitch_from: None,
            lowpass_from: None,
            at: None,
            hits: None,
            kind: None,
            near: near(),
            vol: Keyed::Const(1.0),
            pan: Keyed::Const(0.0),
            fade_in: 0,
            fade_out: 0,
        }
    }

    /// How the sound's own time runs (a sound with `follow` uses the strip's clock).
    pub fn clock(&self) -> Clock<'_> {
        Clock {
            from: self.frames[0] as f64,
            to: self.frames[1] as f64 + 1.0,
            trim: self.trim,
            speed: self.speed,
            remap: self.remap.as_ref(),
            reverse: self.reverse,
        }
    }

    /// Length in frames.
    pub fn len(&self) -> u32 {
        (self.frames[1] - self.frames[0] + 1).max(0) as u32
    }

    /// `true` for a zero-length sound.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(remap: Option<Remap>, reverse: bool) -> Strip {
        let kind = StripKind::Movie {
            file: "a.mp4".into(),
        };
        let mut s = Strip::new("m", kind, [10, 50]);
        s.trim = 5;
        s.remap = remap;
        s.reverse = reverse;
        s
    }

    #[test]
    fn speed_keys_add_up() {
        // 1 until 20, down to 0.5 at 30, held at 0.5
        let s = clip(Some(Remap::Speed(vec![(20, 1.0), (30, 0.5)])), false);
        let c = s.clock();
        assert_eq!(
            [c.at(10.0), c.at(20.0), c.at(30.0), c.at(50.0)],
            [5.0, 15.0, 22.5, 32.5]
        );
        assert!((c.rate(15.0) - 1.0).abs() < 1e-3);
        assert!((c.rate(25.0) - 0.75).abs() < 1e-3);
        assert!((c.rate(50.0) - 0.5).abs() < 1e-3);
        // the same as adding the speed up in small steps
        let k = Keyed::Keys(vec![(20, 1.0), (30, 0.5)]);
        let sum: f64 = (0..4000)
            .map(|i| k.at64(10.0 + (i as f64 + 0.5) / 100.0) / 100.0)
            .sum();
        assert!((sum - 27.5).abs() < 1e-6, "{sum}");
    }

    #[test]
    fn hold_and_rewind() {
        let s = clip(
            Some(Remap::Speed(vec![
                (20, 1.0),
                (21, 0.0),
                (30, 0.0),
                (31, -1.0),
            ])),
            false,
        );
        let c = s.clock();
        assert_eq!((c.at(21.0), c.at(30.0), c.rate(25.0)), (15.5, 15.5, 0.0));
        assert_eq!(c.at(41.0), 5.0);
        assert!((c.rate(40.0) + 1.0).abs() < 1e-3);
    }

    #[test]
    fn time_keys_name_source_frames() {
        let s = clip(
            Some(Remap::Time(Keyed::Keys(vec![
                (10, 0.0),
                (30, 40.0),
                (40, 40.0),
            ]))),
            false,
        );
        let c = s.clock();
        assert_eq!(
            [c.at(10.0), c.at(20.0), c.at(35.0), c.at(50.0)],
            [0.0, 20.0, 40.0, 40.0]
        );
        // the first and last frame of a clip keep the full speed of their side
        assert!((c.rate(10.0) - 2.0).abs() < 1e-3);
        assert_eq!(c.rate(35.0), 0.0);
        let s = clip(Some(Remap::Time(Keyed::Const(12.0))), false);
        assert_eq!(s.clock().span(s.frames), [12.0, 12.0]);
    }

    #[test]
    fn reverse_plays_the_same_frames() {
        for remap in [None, Some(Remap::Speed(vec![(10, 1.0), (50, 0.25)]))] {
            let (f, b) = (clip(remap.clone(), false), clip(remap, true));
            assert_eq!(f.clock().span(f.frames), b.clock().span(b.frames));
            assert_eq!(b.source_frame(50), 5.0);
            assert!((f.clock().rate(30.0) + b.clock().rate(30.0)).abs() < 1e-3);
        }
    }

    #[test]
    fn a_followed_sound_sits_on_its_picture() {
        for reverse in [false, true] {
            let mut q = Sequence::default();
            q.strips.push(clip(
                Some(Remap::Speed(vec![(10, 1.0), (50, 0.5)])),
                reverse,
            ));
            let mut a = Sound::new("a", "a.mp4", [10, 50]);
            a.follow = Some("m".into());
            let c = q.sound_clock(&a);
            for f in [10, 23, 50] {
                // the picture stands for one frame: compare with the sound in its middle
                let pic = q.strips[0].source_frame(f) + 0.5;
                assert!((c.at(f as f64 + 0.5) - pic).abs() <= 0.5, "{f} {reverse}");
            }
        }
    }
}
