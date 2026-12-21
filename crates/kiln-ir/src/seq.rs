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
    pub strips: Vec<Strip>,
    pub sounds: Vec<Sound>,
}

impl Sequence {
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
        match self {
            Keyed::Const(v) => *v,
            Keyed::Keys(k) => {
                let Some(first) = k.first() else { return 0.0 };
                if f <= first.0 as f64 {
                    return first.1;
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
                        return (a.1 as f64 + (b.1 - a.1) as f64 * t) as f32;
                    }
                }
                k[k.len() - 1].1
            }
        }
    }

    /// `true` if this is the constant `v`.
    pub fn is(&self, v: f32) -> bool {
        matches!(self, Keyed::Const(c) if *c == v)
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
        self.trim as f64 + (f - self.frames[0]) as f64 * self.speed as f64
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
            vol: Keyed::Const(1.0),
            pan: Keyed::Const(0.0),
            fade_in: 0,
            fade_out: 0,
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
