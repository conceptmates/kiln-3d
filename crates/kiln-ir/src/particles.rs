//! Particle systems on objects (`particles` / `force` / `rule` lines). Plain data; `kiln-phys` simulates it.
use crate::Id;
use serde::{Deserialize, Serialize};

/// A value, or a range each particle draws from: `[lo, hi]`.
pub type Span = [f32; 2];

/// Where particles are born, in the object's own space.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Point,
    /// `area.x` long, along X.
    Line,
    /// `area` = full size.
    Box,
    /// `area.x` = radius; inside the ball.
    Sphere,
    /// `area.x` = radius, flat in XY.
    Disc,
    /// Faces of an object's mesh, by area.
    Mesh(Id),
    /// Inside an object's closed mesh.
    Volume(Id),
    /// Vertices of an object that are in a vertex group.
    Group(Id, String),
    /// Continuously from every living particle of another system.
    Each(Id),
    /// Where and when another system's particles are born, die or hit something.
    Birth(Id),
    Death(Id),
    Hit(Id),
}

impl Source {
    /// The object or system it reads.
    pub fn of(&self) -> Option<Id> {
        match self {
            Source::Mesh(i) | Source::Volume(i) | Source::Group(i, _) => Some(*i),
            _ => self.parent(),
        }
    }
    pub fn of_mut(&mut self) -> Option<&mut Id> {
        match self {
            Source::Mesh(i)
            | Source::Volume(i)
            | Source::Group(i, _)
            | Source::Each(i)
            | Source::Birth(i)
            | Source::Death(i)
            | Source::Hit(i) => Some(i),
            _ => None,
        }
    }
    /// The system this one is born from.
    pub fn parent(&self) -> Option<Id> {
        match self {
            Source::Each(i) | Source::Birth(i) | Source::Death(i) | Source::Hit(i) => Some(*i),
            _ => None,
        }
    }
}

/// What a particle does when it meets a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnHit {
    /// Passes through.
    #[default]
    None,
    Bounce,
    Slide,
    Stick,
    Die,
}

impl OnHit {
    pub const NAMES: [&'static str; 5] = ["none", "bounce", "slide", "stick", "die"];
    pub const ALL: [OnHit; 5] = [
        OnHit::None,
        OnHit::Bounce,
        OnHit::Slide,
        OnHit::Stick,
        OnHit::Die,
    ];
}

/// How a particle is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Draw {
    /// Soft round dot facing the camera.
    #[default]
    Dot,
    /// Square facing the camera, for the material's textures and flipbooks.
    Card,
    /// Soft line along the velocity, `stretch` seconds long.
    Streak,
    /// Ribbon along the last `trail` seconds of the path.
    Trail,
    /// Copies of the `inst` objects.
    Inst,
    /// A soft ball of fog; `mat volume=` gives density and colour.
    Fog,
}

impl Draw {
    pub const NAMES: [&'static str; 6] = ["dot", "card", "streak", "trail", "inst", "fog"];
    pub const ALL: [Draw; 6] = [Draw::Dot, Draw::Card, Draw::Streak, Draw::Trail, Draw::Inst, Draw::Fog];
}

/// Orientation of cards and instances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    /// Cards face the camera; instances keep a random turn and spin.
    #[default]
    Auto,
    /// Local Z (cards: up) along the velocity.
    Vel,
    /// Random turn, then `spin` about a random axis.
    Tumble,
    /// Upright: only a random turn about Z.
    Up,
}

impl Align {
    pub const NAMES: [&'static str; 4] = ["auto", "vel", "tumble", "up"];
    pub const ALL: [Align; 4] = [Align::Auto, Align::Vel, Align::Tumble, Align::Up];
}

/// Force field types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForceKind {
    /// Curl noise, m/s².
    Turbulence,
    /// Swirl round `axis` through `at`, m/s².
    Vortex,
    /// Pull to a point, object or curve, m/s² (negative = push away).
    Attract,
    /// Circle round `axis` through `at` at `speed` m/s, held at `radius`.
    Orbit,
    /// Travel along the `along` curve at `speed` m/s.
    Path,
    /// Keep together with neighbours (boids).
    Flock,
}

impl ForceKind {
    pub const NAMES: [&'static str; 6] =
        ["turbulence", "vortex", "attract", "orbit", "path", "flock"];
    pub const ALL: [ForceKind; 6] = [
        ForceKind::Turbulence,
        ForceKind::Vortex,
        ForceKind::Attract,
        ForceKind::Orbit,
        ForceKind::Path,
        ForceKind::Flock,
    ];
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// One `force` line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Force {
    pub kind: ForceKind,
    /// Centre: an object (moving ones are followed) ...
    pub to: Option<Id>,
    /// ... or a world point (with `to`: an offset from it).
    pub at: [f32; 3],
    pub axis: [f32; 3],
    /// Curve points, world space.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub along: Vec<[f32; 3]>,
    /// m/s² (orbit, path: how firmly, 1/s).
    pub strength: f32,
    /// Reach, m (0 = everywhere); orbit: the circle's radius; flock: how far a neighbour is seen.
    pub radius: f32,
    /// Turbulence: size of the swirls, m.
    pub scale: f32,
    /// Turbulence: how fast they change, 1/s. Orbit, path, flock: m/s.
    pub speed: f32,
    /// Flock: match headings, keep together, keep apart.
    pub flock: [f32; 3],
}

impl Force {
    pub fn new(kind: ForceKind) -> Force {
        use ForceKind::*;
        Force {
            kind,
            to: None,
            at: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            along: vec![],
            strength: match kind {
                Orbit | Path => 4.0,
                Flock => 1.0,
                _ => 2.0,
            },
            radius: match kind {
                Orbit | Flock => 1.0,
                _ => 0.0,
            },
            scale: 1.0,
            speed: match kind {
                Turbulence => 0.5,
                Flock => 2.0,
                _ => 1.0,
            },
            flock: [1.0, 1.0, 1.5],
        }
    }
}

/// Code that drives a system step by step: a plugin's operator and its arguments (a JSON object).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Code {
    /// `plugin` or `plugin.op`.
    pub op: String,
    pub args: String,
}

/// A particle system.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Particles {
    pub from: Source,
    pub area: [f32; 3],
    /// Births per second (drawn again every frame); with `Each`, per living particle.
    pub rate: Span,
    /// Births per event of another system.
    pub count: Span,
    /// Births at once: (frame, count).
    pub burst: Vec<(i32, Span)>,
    /// Emission runs from the start of the first frame to the start of the last (`None` = the whole range).
    pub frames: Option<[i32; 2]>,
    /// Seconds simulated before the first frame, so rain is already falling.
    pub warm: f32,
    /// Seconds.
    pub life: Span,
    /// Most particles alive at once.
    pub max: u32,
    pub seed: u32,
    /// m/s, in the object's own axes.
    pub vel: [f32; 3],
    /// m/s outwards (along the face, away from the centre, or any direction from a point).
    pub speed: Span,
    /// Half angle of the cone round `vel`, rad.
    pub spread: f32,
    /// Share of the emitter's (or parent particle's) velocity it starts with.
    pub inherit: f32,
    /// Share of the world's gravity.
    pub gravity: f32,
    /// How fast it takes on the air's speed, 1/s.
    pub drag: Span,
    /// Share of the world's wind.
    pub wind: f32,
    /// m/s, 0 = no limit.
    pub max_speed: f32,
    /// rad/s.
    pub spin: Span,
    pub hit: OnHit,
    pub bounce: f32,
    pub friction: f32,
    /// Steps per frame.
    pub steps: u32,
    pub draw: Draw,
    pub inst: Vec<Id>,
    /// Width, m (instances: scale).
    pub size: Span,
    pub align: Align,
    /// Streak length, s.
    pub stretch: f32,
    /// Trail length, s.
    pub trail: f32,
    /// Each particle takes one of these (linear RGB); empty = white.
    pub color: Vec<[f32; 3]>,
    /// Light it gives off in its own colour, W/m².
    pub glow: Span,
    /// Lights that carry the glow onto the scene; `None` = a few when it is bright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lights: Option<u32>,
    pub opacity: Span,
    /// Shares of the life spent fading in and out.
    pub fade: [f32; 2],
    /// Flipbook columns, rows and frames per second (0 = once over the life).
    pub flip: Option<[f32; 3]>,
    /// Lit from both sides like smoke or dust.
    pub soft: bool,
    pub mat: Option<Id>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forces: Vec<Force>,
    /// `rule` lines: expressions run for every particle ([`crate::expr`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Code>,
}

impl Default for Particles {
    fn default() -> Self {
        Particles {
            from: Source::Point,
            area: [1.0; 3],
            rate: [0.0; 2],
            count: [1.0; 2],
            burst: vec![],
            frames: None,
            warm: 0.0,
            life: [1.0; 2],
            max: 1_000_000,
            seed: 0,
            vel: [0.0; 3],
            speed: [0.0; 2],
            spread: 0.0,
            inherit: 0.0,
            gravity: 1.0,
            drag: [0.0; 2],
            wind: 1.0,
            max_speed: 0.0,
            spin: [0.0; 2],
            hit: OnHit::None,
            bounce: 0.3,
            friction: 0.5,
            steps: 2,
            draw: Draw::Dot,
            inst: vec![],
            size: [0.02; 2],
            align: Align::Auto,
            stretch: 0.02,
            trail: 0.5,
            color: vec![],
            glow: [0.0; 2],
            lights: None,
            opacity: [1.0; 2],
            fade: [0.0; 2],
            flip: None,
            soft: false,
            mat: None,
            forces: vec![],
            rules: vec![],
            code: None,
        }
    }
}

/// What a rule can read, in register order. `age` runs 0..1 over the life, `t` is seconds since birth, `rand` is the
/// particle's own number in 0..1, `time` is seconds from the first frame.
pub const RULE_VARS: [(&str, crate::expr::Ty); 17] = {
    use crate::expr::Ty::*;
    [
        ("age", Num),
        ("t", Num),
        ("id", Num),
        ("rand", Num),
        ("time", Num),
        ("frame", Num),
        ("speed", Num),
        ("birth", Vec),
        ("pos", Vec),
        ("vel", Vec),
        ("spin", Num),
        ("life", Num),
        ("size", Num),
        ("color", Vec),
        ("glow", Num),
        ("opacity", Num),
        ("cell", Num),
    ]
};
/// What a rule can set. The first four are the particle's state: `+=` adds that much per second. The others are looks,
/// worked out afresh from the birth value every frame. `cell` is the flipbook picture.
pub const RULE_SETS: [(&str, crate::expr::Ty); 9] = {
    use crate::expr::Ty::*;
    [
        ("pos", Vec),
        ("vel", Vec),
        ("spin", Num),
        ("life", Num),
        ("size", Num),
        ("color", Vec),
        ("glow", Num),
        ("opacity", Num),
        ("cell", Num),
    ]
};
/// The first [`RULE_SETS`] entries, which change the motion.
pub const RULE_STATE: usize = 4;

impl Particles {
    /// Compile the rules: (state, looks).
    ///
    /// ```
    /// let mut p = kiln_ir::particles::Particles::default();
    /// p.rules = vec!["k = 1-age; size = 0.02*k".into(), "vel += curl(pos*2)*0.3*k".into()];
    /// let (state, looks) = p.programs().unwrap();
    /// assert_eq!((state.outs.len(), looks.outs.len()), (1, 1));
    /// p.rules = vec!["vel *= 0.9".into()];
    /// assert!(p.programs().unwrap_err().1.to_string().contains("drag="));
    /// ```
    pub fn programs(
        &self,
    ) -> Result<(crate::expr::Program, crate::expr::Program), (usize, crate::expr::ExprError)> {
        use crate::expr::*;
        let mut all: Vec<(usize, Stmt)> = vec![];
        for (i, r) in self.rules.iter().enumerate() {
            all.extend(parse(r).map_err(|e| (i, e))?.into_iter().map(|s| (i, s)));
        }
        let mut split = [vec![], vec![]];
        for (i, s) in &all {
            let state = RULE_SETS[..RULE_STATE].iter().any(|t| t.0 == s.name);
            let set = RULE_SETS.iter().any(|t| t.0 == s.name);
            if state && s.assign == Assign::Mul && s.name != "life" {
                return Err((
                    *i,
                    ExprError {
                        col: s.col,
                        msg: format!("'{} *=' would depend on the step length", s.name),
                        hint: format!("slow down with drag= or {0} += -{0}*2 (per second)", s.name),
                    },
                ));
            }
            // a local value may serve both halves; unused ones cost nothing
            for (k, half) in split.iter_mut().enumerate() {
                if !set || (k == 0) == state {
                    half.push(s.clone());
                }
            }
            // errors in the line that has them
            let upto: Vec<Stmt> = all
                .iter()
                .take_while(|x| x.0 <= *i)
                .map(|x| x.1.clone())
                .collect();
            compile(&upto, &RULE_VARS, &RULE_SETS).map_err(|e| (*i, e))?;
        }
        let last = self.rules.len().saturating_sub(1);
        let c = |st: &[Stmt]| compile(st, &RULE_VARS, &RULE_SETS).map_err(|e| (last, e));
        Ok((c(&split[0])?, c(&split[1])?))
    }
}
