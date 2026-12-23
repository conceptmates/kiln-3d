//! Liquid that pours, fills and comes to rest (`liquid` lines). Plain data; kiln-fluid simulates it, kiln-io keeps it.
use crate::Id;
use serde::{Deserialize, Serialize};

/// What it is: the look and how thick it flows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    #[default]
    Water,
    Milk,
    Oil,
    Honey,
}

impl What {
    /// `.kiln` spelling, in enum order.
    pub const NAMES: [&'static str; 4] = ["water", "milk", "oil", "honey"];
    pub const ALL: [What; 4] = [What::Water, What::Milk, What::Oil, What::Honey];

    /// Kinematic viscosity, m²/s.
    ///
    /// ```
    /// use kiln_ir::liquid::What;
    /// assert!(What::Honey.thick() > 1000.0 * What::Water.thick());
    /// ```
    pub fn thick(self) -> f32 {
        match self {
            What::Water => 1e-6,
            What::Milk => 2e-6,
            What::Oil => 8e-5,
            What::Honey => 3.5e-3,
        }
    }

    /// How steeply the edge of a spill rises from a table (contact angle), radians.
    ///
    /// ```
    /// use kiln_ir::liquid::What;
    /// assert!(What::Honey.edge() > What::Water.edge() && What::Oil.edge() < What::Water.edge());
    /// ```
    pub fn edge(self) -> f32 {
        let degrees: f32 = match self {
            What::Water | What::Milk => 45.0,
            What::Oil => 25.0,
            What::Honey => 65.0,
        };
        degrees.to_radians()
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// One body of liquid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Liquid {
    pub what: What,
    /// The open vessel it lies in at the first frame, and the share of what fits in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Id>,
    pub fill: f32,
    /// Litres that come out of a round opening on the object's origin; 0 = none.
    pub pour: f32,
    /// The opening, m, and the way the stream leaves it.
    pub radius: f32,
    pub dir: [f32; 3],
    /// When the stream runs, s after the first frame.
    pub time: [f32; 2],
    /// Kinematic viscosity in place of what `what` has, m²/s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thick: Option<f32>,
    /// About how many drops it is made of.
    pub drops: u32,
    /// The box around where it starts, m. What leaves it is gone.
    pub size: [f32; 3],
    /// Objects it meets; empty = every visible mesh in the box.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub around: Vec<Id>,
    /// Its material in place of the one `what` has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mat: Option<Id>,
}

impl Default for Liquid {
    fn default() -> Self {
        Liquid {
            what: What::Water,
            held: None,
            fill: 0.7,
            pour: 0.2,
            radius: 0.006,
            dir: [0.0, 0.0, -1.0],
            time: [0.0, 2.0],
            thick: None,
            drops: 12000,
            size: [1.5; 3],
            around: vec![],
            mat: None,
        }
    }
}

impl Liquid {
    /// Every object it names.
    pub fn of(&self) -> impl Iterator<Item = Id> + '_ {
        self.held.into_iter().chain(self.around.iter().copied())
    }

    /// Every id it names.
    pub(crate) fn of_mut(&mut self) -> impl Iterator<Item = &mut Id> {
        self.held.iter_mut().chain(&mut self.around).chain(&mut self.mat)
    }
}
