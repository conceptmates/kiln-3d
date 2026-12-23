//! Moves: lines that say how a camera or a thing travels (`move Cam orbit of=Rabbit by=90 frames=0..60`, `move Car path
//! via=0,0,0/4,-2,0`) and how a figure walks (`move Hero walk via=2,-3,0`). They stay in the scene as text and are turned into plain keys when it is drawn (`kiln_io::moves`).
//! Moves of one object are applied in order, each on top of the ones before, so an orbit with a handheld line after it is
//! a handheld orbit. The front of a thing is its -y.
use crate::Id;
use serde::{Deserialize, Serialize};

/// What a move does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MoveKind {
    /// Around `of` by `by` degrees (counterclockwise from above), rising `rise` m.
    Orbit,
    /// `by` m along the view axis.
    Dolly,
    /// `by` m to the right.
    Truck,
    /// `by` m up.
    Crane,
    /// Closer to `of` by the part `by` of the distance.
    Push,
    /// Away from `of` by the part `by` of the distance.
    Pull,
    /// Turn left (`by` > 0) or right.
    Pan,
    /// Turn up (`by` > 0) or down.
    Tilt,
    /// Turn around the view axis.
    Roll,
    /// To the focal length `lens`.
    Zoom,
    /// To the focal length `lens` while `of` keeps its size.
    Dollyzoom,
    /// Focus from where it is to `of`, or to `by` m.
    Focus,
    /// A fast turn to `of`, or by `by` degrees.
    Whip,
    /// Keep looking at `of`.
    Look,
    /// Keep the place relative to `of`.
    Follow,
    /// [`MoveKind::Follow`] from behind: turns with `of` and looks at it.
    Chase,
    /// Through the eyes of `of`: at `at` in its own axes, looking along its -y.
    Pov,
    /// Along the points `via`, looking ahead.
    Path,
    /// [`MoveKind::Path`], flown: rolls into turns and answers late.
    Drone,
    /// The small moves of a hand.
    Handheld,
    /// Hits that die away: at the frames `hits`, or `bpm` times a minute.
    Shake,
    /// Everything before it answers late, like on a spring. Of a bone: it hangs, and swings with what carries it.
    Spring,
    /// Rolls into the turns of everything before it.
    Bank,
    /// A figure walks through the points `via`, or `by` m ahead, or as something else takes it: feet stay where they land.
    Walk,
    /// [`MoveKind::Walk`], both feet in the air between steps.
    Run,
    /// A figure stands, breathes and shifts its weight.
    Idle,
    /// The wings of a rig beat (`upper_arm`, `forearm`, `hand`); the way comes from `path` or `drone`.
    Flap,
}

impl MoveKind {
    pub const ALL: [MoveKind; 27] = [
        MoveKind::Orbit,
        MoveKind::Dolly,
        MoveKind::Truck,
        MoveKind::Crane,
        MoveKind::Push,
        MoveKind::Pull,
        MoveKind::Pan,
        MoveKind::Tilt,
        MoveKind::Roll,
        MoveKind::Zoom,
        MoveKind::Dollyzoom,
        MoveKind::Focus,
        MoveKind::Whip,
        MoveKind::Look,
        MoveKind::Follow,
        MoveKind::Chase,
        MoveKind::Pov,
        MoveKind::Path,
        MoveKind::Drone,
        MoveKind::Handheld,
        MoveKind::Shake,
        MoveKind::Spring,
        MoveKind::Bank,
        MoveKind::Walk,
        MoveKind::Run,
        MoveKind::Idle,
        MoveKind::Flap,
    ];
    /// `.kiln` names, in the order of [`MoveKind::ALL`].
    pub const NAMES: [&'static str; 27] = [
        "orbit", "dolly", "truck", "crane", "push", "pull", "pan", "tilt", "roll", "zoom", "dollyzoom", "focus", "whip", "look",
        "follow", "chase", "pov", "path", "drone", "handheld", "shake", "spring", "bank", "walk", "run", "idle",
        "flap",
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().position(|k| *k == self).map_or("", |i| Self::NAMES[i])
    }

    /// What the move cannot do without: names of keys, any of them is enough. Empty: nothing.
    pub fn needs(self) -> &'static [&'static str] {
        use MoveKind::*;
        match self {
            Orbit | Push | Pull | Look | Follow | Chase | Pov => &["of"],
            Dollyzoom | Zoom => &["lens"],
            Focus | Whip => &["of", "by"],
            Path | Drone => &["via"],
            Dolly | Truck | Crane | Pan | Tilt | Roll => &["by"],
            Shake => &["hits", "bpm"],
            Handheld | Spring | Bank | Walk | Run | Idle | Flap => &[],
        }
    }

    /// Done with the legs of a rig.
    pub fn legs(self) -> bool {
        matches!(self, MoveKind::Walk | MoveKind::Run | MoveKind::Idle)
    }
}

/// How a move starts and stops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ease {
    Linear,
    /// Starts slowly.
    In,
    /// Stops slowly.
    Out,
    #[default]
    Smooth,
    /// Starts and stops very slowly, fast between.
    Snap,
}

impl Ease {
    pub const NAMES: [&'static str; 5] = ["linear", "in", "out", "smooth", "snap"];
    pub const ALL: [Ease; 5] = [Ease::Linear, Ease::In, Ease::Out, Ease::Smooth, Ease::Snap];

    /// Part of the way after the part `t` of the time.
    ///
    /// ```
    /// use kiln_ir::moves::Ease;
    /// for e in Ease::ALL {
    ///     assert!(e.at(-1.0) == 0.0 && e.at(0.0) == 0.0 && (e.at(1.0) - 1.0).abs() < 1e-12 && e.at(2.0) == e.at(1.0));
    /// }
    /// assert_eq!(Ease::Smooth.at(0.5), 0.5);
    /// ```
    pub fn at(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::In => t * t,
            Ease::Out => t * (2.0 - t),
            Ease::Smooth => t * t * (3.0 - 2.0 * t),
            Ease::Snap => t * t * t * t * (35.0 - t * (84.0 - t * (70.0 - 20.0 * t))),
        }
    }
}

/// A point a path goes through.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Via {
    At([f32; 3]),
    /// Where an object is, at every frame.
    Obj(Id),
}

/// One move. `None` = the default of its kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub kind: MoveKind,
    /// The bone of the armature that swings, with those that hang on it; `None`: the object itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
    /// First and last frame; `None` = the whole timeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<[i32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<Ease>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<Id>,
    /// Degrees, metres or a part, by kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rise: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<Via>,
    /// How late it answers, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lag: Option<f32>,
    /// How far ahead on the path it looks, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<f32>,
    /// Strength of shakes and of the roll into turns, 1 = natural.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f32>,
    /// Shakes per second, 1 = natural; of a walk, m/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f32>,
    /// Time a hit takes to die away, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decay: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
}

impl Move {
    pub fn new(kind: MoveKind) -> Move {
        Move {
            kind,
            bone: None,
            frames: None,
            ease: None,
            of: None,
            by: None,
            rise: None,
            lens: None,
            at: None,
            via: vec![],
            lag: None,
            ahead: None,
            amount: None,
            speed: None,
            hits: vec![],
            bpm: None,
            decay: None,
            seed: None,
        }
    }

    /// The objects it looks at: `of` and those in `via`.
    pub fn names(&self) -> impl Iterator<Item = Id> + '_ {
        self.of.into_iter().chain(self.via.iter().filter_map(|v| match v {
            Via::Obj(i) => Some(*i),
            Via::At(_) => None,
        }))
    }

    /// The names of [`MoveKind::needs`] this move has.
    pub fn complete(&self) -> bool {
        let n = self.kind.needs();
        n.is_empty()
            || n.iter().any(|k| match *k {
                "of" => self.of.is_some(),
                "by" => self.by.is_some(),
                "lens" => self.lens.is_some(),
                "via" => self.via.len() >= 2,
                "hits" => !self.hits.is_empty(),
                "bpm" => self.bpm.is_some(),
                _ => false,
            })
    }
}

impl crate::Scene {
    /// Frames the shutter is open: `render shutter=`, else half a frame when anything in a film has moves.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("t");
    /// s.timeline.end = 24;
    /// let moves = vec![moves::Move::new(moves::MoveKind::Dolly)];
    /// s.add_object(Object { kind: ObjKind::Camera(Camera::default()), moves, ..Object::new(Id(0), "C") });
    /// assert_eq!(s.shutter(), 0.5);
    /// s.render.shutter_set = true;
    /// assert_eq!(s.shutter(), 0.0);
    /// ```
    pub fn shutter(&self) -> f32 {
        let r = &self.render;
        if !r.shutter_set && r.shutter == 0.0 && self.timeline.end > self.timeline.start && self.has_moves() {
            return 0.5;
        }
        r.shutter
    }

    /// Something has moves, so its keys have to be made before the scene is drawn.
    pub fn has_moves(&self) -> bool {
        self.objects.iter().any(|o| !o.moves.is_empty())
    }

    /// Something that is not a camera has moves: its keys are made before the physics, those of cameras after.
    pub fn things_move(&self) -> bool {
        self.objects.iter().any(|o| !o.moves.is_empty() && !matches!(o.kind, crate::ObjKind::Camera(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match() {
        for (k, n) in MoveKind::ALL.iter().zip(MoveKind::NAMES) {
            assert_eq!(k.name(), n);
            assert_eq!(serde_json::to_value(k).unwrap(), n);
        }
        for (k, n) in Ease::ALL.iter().zip(Ease::NAMES) {
            assert_eq!(serde_json::to_value(k).unwrap(), n);
        }
    }
}
