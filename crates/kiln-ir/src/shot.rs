//! What a camera is asked to show (`cam Hero shot=closeup of=Rabbit angle=low side=left`). The words stay in the scene;
//! where the camera stands is worked out from the subject's real size and what is around it (`kiln_io::shots`).
use crate::Id;
use serde::{Deserialize, Serialize};

/// How much of the subject fills the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    /// The place, with the subject small in it.
    ExtremeWide,
    /// The subject with much around it.
    Wide,
    /// Head to foot.
    Full,
    /// From the knees up.
    MediumWide,
    /// From the waist up.
    #[default]
    Medium,
    /// From the chest up.
    MediumCloseup,
    /// The face.
    Closeup,
    /// A part of the face.
    ExtremeCloseup,
}

impl Size {
    pub const ALL: [Size; 8] = [
        Size::ExtremeWide,
        Size::Wide,
        Size::Full,
        Size::MediumWide,
        Size::Medium,
        Size::MediumCloseup,
        Size::Closeup,
        Size::ExtremeCloseup,
    ];
    /// `.kiln` names, in the order of [`Size::ALL`].
    pub const NAMES: [&'static str; 8] =
        ["extreme_wide", "wide", "full", "medium_wide", "medium", "medium_closeup", "closeup", "extreme_closeup"];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// The upper part of a standing figure that is shown, and how much of the picture's height it takes.
    pub fn figure(self) -> [f64; 2] {
        match self {
            Size::ExtremeWide => [1.0, 0.12],
            Size::Wide => [1.0, 0.45],
            Size::Full => [1.0, 0.84],
            Size::MediumWide => [0.72, 0.88],
            Size::Medium => [0.52, 0.88],
            Size::MediumCloseup => [0.34, 0.88],
            Size::Closeup => [0.2, 0.84],
            Size::ExtremeCloseup => [0.11, 0.98],
        }
    }

    /// How much of the picture any other thing takes, in the direction it fills first.
    pub fn thing(self) -> f64 {
        [0.1, 0.25, 0.6, 0.7, 0.8, 0.9, 1.2, 2.2][self as usize]
    }
}

/// Shots that are more than a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recipe {
    /// Head and shoulders, the eyes sharp, the rest soft.
    Portrait,
    /// The place: sharp from front to back, the horizon on a third. `of` may be left out.
    Landscape,
    /// Through the eyes of the subject, at a second one if there is one.
    Pov,
    /// A small thing as large as the picture.
    Macro,
    /// One thing alone, seen a little from above.
    Product,
    /// A plan: straight down, everything sharp.
    Top,
}

impl Recipe {
    pub const ALL: [Recipe; 6] = [Recipe::Portrait, Recipe::Landscape, Recipe::Pov, Recipe::Macro, Recipe::Product, Recipe::Top];
    pub const NAMES: [&'static str; 6] = ["portrait", "landscape", "pov", "macro", "product", "top"];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// The part of the picture the whole subject takes, in the direction it fills first; `None`: as its size says.
    pub fn whole(self) -> Option<f64> {
        match self {
            Recipe::Portrait | Recipe::Pov => None,
            Recipe::Landscape => Some(0.3),
            Recipe::Macro => Some(0.95),
            Recipe::Product => Some(0.62),
            Recipe::Top => Some(0.8),
        }
    }
}

/// How much what lies behind the subject is blurred. The f-stop follows from the lens, the distance and the subject's
/// depth, so that the subject stays sharp from front to back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blur {
    None,
    Soft,
    Strong,
}

impl Blur {
    pub const ALL: [Blur; 3] = [Blur::None, Blur::Soft, Blur::Strong];
    pub const NAMES: [&'static str; 3] = ["none", "soft", "strong"];

    /// Blur of the background as a part of the picture's width.
    pub fn width(self) -> f64 {
        [0.0, 0.012, 0.035][self as usize]
    }
}

/// What is to be sharp (`sharp=`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sharp {
    /// This one, from front to back.
    On(Id),
    /// This far from the camera, m.
    At(f32),
}

/// Heights the camera looks from by name, in degrees above the subject.
pub const ANGLES: [(&str, f32); 5] = [("eye", 4.0), ("low", -18.0), ("high", 32.0), ("top", 89.0), ("worm", -45.0)];

/// Sides of the subject by name, in degrees counterclockwise from its front seen from above: its own left is at 90.
pub const SIDES: [(&str, f32); 8] = [
    ("front", 0.0),
    ("front_left", 45.0),
    ("left", 90.0),
    ("back_left", 135.0),
    ("back", 180.0),
    ("back_right", -135.0),
    ("right", -90.0),
    ("front_right", -45.0),
];

/// Where the subject stands in the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// On a third with room to look into; in the middle when it looks at the camera.
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

impl Place {
    pub const ALL: [Place; 4] = [Place::Auto, Place::Left, Place::Center, Place::Right];
    pub const NAMES: [&'static str; 4] = ["auto", "left", "center", "right"];
}

/// What a camera shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub size: Size,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Recipe>,
    /// One subject, or two to have both in the picture.
    pub of: Vec<Id>,
    /// Over the shoulder of this one.
    pub over: Option<Id>,
    /// Degrees above the subject, see [`ANGLES`].
    pub angle: f32,
    /// Degrees around the subject from its front, see [`SIDES`].
    pub side: f32,
    /// Degrees the horizon leans.
    pub dutch: f32,
    pub place: Place,
    /// The frame it is composed for; `None` = the first.
    pub at: Option<i32>,
}

impl Default for Shot {
    fn default() -> Self {
        let (size, place) = Default::default();
        Shot { size, recipe: None, of: vec![], over: None, angle: ANGLES[0].1, side: 25.0, dutch: 0.0, place, at: None }
    }
}

impl Shot {
    /// What the word alone means: every other key replaces a part of it.
    pub fn new(size: Size, recipe: Option<Recipe>) -> Shot {
        let s = Shot { size, recipe, ..Shot::default() };
        match recipe {
            Some(Recipe::Portrait) => Shot { size: Size::MediumCloseup, angle: 2.0, ..s },
            Some(Recipe::Landscape) => Shot { size: Size::Wide, angle: 8.0, side: 0.0, ..s },
            Some(Recipe::Macro) => Shot { size: Size::ExtremeCloseup, angle: 25.0, place: Place::Center, ..s },
            Some(Recipe::Product) => Shot { size: Size::Full, angle: 12.0, side: 30.0, place: Place::Center, ..s },
            Some(Recipe::Top) => Shot { size: Size::Full, angle: 89.0, side: 0.0, place: Place::Center, ..s },
            Some(Recipe::Pov) => Shot { angle: 0.0, side: 0.0, ..s },
            None => s,
        }
    }

    /// Focal length in mm on a sensor 36 mm wide.
    pub fn lens(&self) -> f32 {
        match self.recipe {
            Some(Recipe::Landscape) => 24.0,
            Some(Recipe::Pov | Recipe::Top) => 35.0,
            Some(Recipe::Portrait | Recipe::Product) => 85.0,
            Some(Recipe::Macro) => 100.0,
            None if self.over.is_some() => 50.0,
            None if self.of.len() > 1 => 40.0,
            None => [24.0, 28.0, 40.0, 45.0, 50.0, 70.0, 85.0, 100.0][self.size as usize],
        }
    }

    pub fn blur(&self) -> Blur {
        match self.recipe {
            Some(Recipe::Portrait) => Blur::Strong,
            Some(Recipe::Macro | Recipe::Product) => Blur::Soft,
            Some(_) => Blur::None,
            None if self.size <= Size::Wide => Blur::None,
            None => Blur::Soft,
        }
    }
}

impl crate::Camera {
    /// The blur Kiln works out for it: the one asked for, or the one its shot has. `None`: it has an f-stop, or no blur.
    pub fn works_out(&self) -> Option<Blur> {
        if self.dof.as_ref().is_some_and(|d| d.fstop > 0.0) || !matches!(self.proj, crate::Proj::Persp) {
            return None;
        }
        self.blur.or(self.sharp.map(|_| Blur::Soft)).or(self.shot.as_ref().map(Shot::blur)).filter(|b| *b != Blur::None)
    }
}

impl crate::Scene {
    /// A camera is described by a shot or a blur, so its place or f-stop has to be worked out before the scene is drawn.
    pub fn has_shots(&self) -> bool {
        self.objects.iter().any(|o| {
            matches!(&o.kind, crate::ObjKind::Camera(c) if c.shot.is_some() || c.blur.is_some() || c.sharp.is_some())
        })
    }
}
