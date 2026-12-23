//! Smoke and fire in a box of cells (`smoke` lines). Plain data; kiln-fluid simulates it, kiln-io reads files.
use crate::Id;
use serde::{Deserialize, Serialize};

/// Where the gas comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    /// A flat round bed on the object's origin, `radius` wide.
    #[default]
    Disc,
    /// A ball around it.
    Ball,
    /// An object's shape: its cells, and one around it.
    Mesh(Id),
}

/// One body of smoke or fire. It fills a box that stands on the object's origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Smoke {
    /// Smoke from a `.vdb` file (`#` = the frame's digits) in place of a simulation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub from: From,
    pub radius: f32,
    /// The box, m.
    pub size: [f32; 3],
    /// Cells along its longest side.
    pub detail: u32,
    /// How much burns: 0 = smoke only, 1 = a camp fire's flames.
    pub fire: f32,
    /// How much smoke there is.
    pub soot: f32,
    /// Extinction of the smoke, 1/m, where it is thickest.
    pub density: f32,
    /// Share of the light it scatters, per colour: 0.02 = black oil smoke, 0.9 = steam.
    pub color: [f32; 3],
    /// Brightness of the flames.
    pub glow: f32,
    /// Colour temperature of the hottest flames, K.
    pub temp: f32,
    /// Upward pull on hot gas, m/s².
    pub lift: f32,
    /// Lively small whirls, 0 to 1 and more.
    pub swirl: f32,
    /// How uneven the source is, 0 to 1.
    pub flicker: f32,
    /// How long smoke lasts, s; 0 = it stays.
    pub fade: f32,
    /// Speed it comes out with, m/s.
    pub speed: [f32; 3],
    /// Share of the scene's wind it takes.
    pub wind: f32,
    /// Seconds simulated before the first frame.
    pub warm: f32,
    /// Objects the gas flows around.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub around: Vec<Id>,
    /// Strength of the lamps that stand for the light of the flames: 0 = none, 1 = what the flames give.
    pub lamp: f32,
}

impl Default for Smoke {
    fn default() -> Self {
        Smoke {
            file: None,
            from: From::Disc,
            radius: 0.2,
            size: [1.2, 1.2, 2.0],
            detail: 80,
            fire: 0.0,
            soot: 1.0,
            density: 6.0,
            color: [0.55; 3],
            glow: 1.0,
            temp: 1900.0,
            lift: 9.0,
            swirl: 0.5,
            flicker: 0.6,
            fade: 4.0,
            speed: [0.0; 3],
            wind: 1.0,
            warm: 2.0,
            around: vec![],
            lamp: 1.0,
        }
    }
}

impl Smoke {
    /// Every object it names.
    pub fn of(&self) -> impl Iterator<Item = Id> + '_ {
        let from = if let From::Mesh(i) = self.from { Some(i) } else { None };
        from.into_iter().chain(self.around.iter().copied())
    }

    pub(crate) fn of_mut(&mut self) -> impl Iterator<Item = &mut Id> {
        let from = if let From::Mesh(i) = &mut self.from { Some(i) } else { None };
        from.into_iter().chain(&mut self.around)
    }
}
