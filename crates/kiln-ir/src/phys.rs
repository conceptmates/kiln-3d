//! Physics on objects: rigid bodies, cloth and joints (`physics` / `body` / `cloth` / `joint` lines).
//! Plain data; `kiln-phys` simulates it and bakes the result into ordinary tracks and morph targets.
use crate::Id;
use serde::{Deserialize, Serialize};

/// Scene-wide physics settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Physics {
    /// m/s².
    pub gravity: [f32; 3],
    /// Rigid solver steps per frame.
    pub substeps: u32,
    /// Simulated frames (`None` = the timeline). Before the range nothing has moved; after it the last pose holds.
    pub frames: Option<[i32; 2]>,
    /// Wind velocity, m/s (acts on cloth).
    pub wind: [f32; 3],
    /// Wind turbulence: 0 = steady, 1 = gusts as strong as the wind.
    pub gust: f32,
    /// Seed of the gusts.
    pub seed: u32,
}

impl Default for Physics {
    fn default() -> Self {
        Physics {
            gravity: [0.0, 0.0, -9.81],
            substeps: 10,
            frames: None,
            wind: [0.0; 3],
            gust: 0.0,
            seed: 0,
        }
    }
}

/// What an object does in the simulation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Phys {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloth: Option<Cloth>,
    /// Joints from this body to another body or the world.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<Joint>,
    /// Particle system emitted by this object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub particles: Option<Box<crate::particles::Particles>>,
    /// Smoke or fire that stands on this object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoke: Option<Box<crate::smoke::Smoke>>,
    /// Liquid that starts here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid: Option<Box<crate::liquid::Liquid>>,
    /// Sea this object stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<Box<crate::water::Water>>,
}

impl Phys {
    /// The simulation changes its shape: a cloth or a soft body.
    pub fn bends(&self) -> bool {
        self.cloth.is_some() || self.body.as_ref().is_some_and(|b| b.kind == BodyKind::Soft)
    }
}

impl Phys {
    /// Every id the physics lines name.
    pub(crate) fn ids_mut(&mut self) -> Vec<&mut Id> {
        let mut v: Vec<&mut Id> = self
            .joints
            .iter_mut()
            .filter_map(|j| j.to.as_mut())
            .collect();
        if let Some(p) = &mut self.particles {
            v.extend(p.from.of_mut());
            v.extend(p.inst.iter_mut());
            v.extend(p.mat.as_mut());
            v.extend(p.forces.iter_mut().filter_map(|f| f.to.as_mut()));
        }
        if let Some(x) = &mut self.smoke {
            v.extend(x.of_mut());
        }
        if let Some(x) = &mut self.liquid {
            v.extend(x.of_mut());
        }
        v.extend(self.water.iter_mut().flat_map(|w| w.floats.iter_mut().map(|f| &mut f.obj)));
        v
    }
}

/// How a rigid body moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyKind {
    /// Moved by the simulation.
    #[default]
    Active,
    /// Never moves.
    Passive,
    /// Follows its tracks (or its parent's) and pushes active bodies.
    Animated,
    /// Moved by the simulation, and gives way: jelly, a cushion, a tyre.
    Soft,
}

impl BodyKind {
    /// `.kiln` spelling, in enum order.
    pub const NAMES: [&'static str; 4] = ["active", "passive", "animated", "soft"];
    /// ```
    /// assert_eq!(kiln_ir::phys::BodyKind::Passive.name(), "passive");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
    /// The simulation says where it goes, not its tracks.
    /// ```
    /// use kiln_ir::phys::BodyKind::*;
    /// assert_eq!([Active, Passive, Animated, Soft].map(|k| k.falls()), [true, false, false, true]);
    /// ```
    pub fn falls(self) -> bool {
        matches!(self, BodyKind::Active | BodyKind::Soft)
    }
}

/// Collision shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyShape {
    /// Primitives get their exact shape; other meshes a hull (active) or the mesh itself (passive, animated).
    #[default]
    Auto,
    Box,
    Sphere,
    Capsule,
    Cylinder,
    Hull,
    /// The triangles. An active body gets a convex decomposition of them.
    Mesh,
}

impl BodyShape {
    /// `.kiln` spelling, in enum order.
    pub const NAMES: [&'static str; 7] = [
        "auto", "box", "sphere", "capsule", "cylinder", "hull", "mesh",
    ];
    /// ```
    /// assert_eq!(kiln_ir::phys::BodyShape::Hull.name(), "hull");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// Default body density, kg/m³ (light wood).
pub const DENSITY: f32 = 500.0;

/// A rigid body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Body {
    pub kind: BodyKind,
    pub shape: BodyShape,
    /// kg; wins over `density`.
    pub mass: Option<f32>,
    /// kg/m³.
    pub density: f32,
    /// Coulomb coefficient; a contact uses the geometric mean of the two bodies.
    pub friction: f32,
    /// Restitution 0..1; a contact uses the larger of the two bodies.
    pub bounce: f32,
    /// Share of linear / angular velocity lost per second.
    pub damping: [f32; 2],
    /// Start velocity, m/s. All zero = the velocity its tracks have at the start frame.
    pub vel: [f32; 3],
    /// Start angular velocity, rad/s about the world axes.
    pub spin: [f32; 3],
    /// Frame an active body is let go; it follows its tracks until then (`None` = the first simulated frame).
    pub start: Option<i32>,
    /// Soft: Young's modulus, Pa (jelly 5e3, cushion 2e4, tyre 1e6). `None` = a firm jelly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stiffness: Option<f32>,
    /// Soft: size of its elastic cells, m (`None` = ten along the longest side).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<f32>,
}

impl Default for Body {
    fn default() -> Self {
        Body {
            kind: BodyKind::Active,
            shape: BodyShape::Auto,
            mass: None,
            density: DENSITY,
            friction: 0.5,
            bounce: 0.0,
            damping: [0.04, 0.1],
            vel: [0.0; 3],
            spin: [0.0; 3],
            start: None,
            stiffness: None,
            detail: None,
        }
    }
}

/// Cloth material presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fabric {
    #[default]
    Cotton,
    Silk,
    Linen,
    Leather,
}

impl Fabric {
    /// `.kiln` spelling, in enum order.
    pub const NAMES: [&'static str; 4] = ["cotton", "silk", "linen", "leather"];
    /// ```
    /// assert_eq!(kiln_ir::phys::Fabric::Silk.name(), "silk");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// The preset's physical values.
    ///
    /// ```
    /// use kiln_ir::phys::Fabric;
    /// assert!(Fabric::Silk.values().bend < Fabric::Leather.values().bend);
    /// ```
    pub fn values(self) -> FabricValues {
        let v = |density, stretch, shear, bend, thickness, friction| FabricValues {
            density,
            stretch,
            shear,
            bend,
            thickness,
            friction,
        };
        match self {
            Fabric::Cotton => v(0.15, 3000.0, 60.0, 8e-6, 0.003, 0.5),
            Fabric::Silk => v(0.08, 3500.0, 30.0, 1.5e-6, 0.002, 0.25),
            Fabric::Linen => v(0.25, 5000.0, 120.0, 4e-5, 0.003, 0.5),
            Fabric::Leather => v(0.9, 15000.0, 3000.0, 1.5e-3, 0.004, 0.6),
        }
    }
}

/// Physical cloth values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FabricValues {
    /// kg/m².
    pub density: f32,
    /// Membrane stiffness along the edges, N/m.
    pub stretch: f32,
    /// Diagonal (shear) stiffness, N/m.
    pub shear: f32,
    /// Bending rigidity, N·m.
    pub bend: f32,
    /// Gap kept to other surfaces and to itself, m.
    pub thickness: f32,
    pub friction: f32,
}

/// A cloth sheet; `None` values come from the preset.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cloth {
    pub fabric: Fabric,
    /// Fixed vertices: `top`, `bottom`, `left`, `right`, `front`, `back`, `corners`, `<side>/N` (N evenly spaced
    /// points of that side), `@Obj` (vertices touching an object), `group:<name>` (a vertex group). Pins follow
    /// the cloth object's own motion (`@Obj` pins follow that object).
    pub pin: Vec<String>,
    /// Longest edge of the simulated mesh, m: coarser meshes are subdivided.
    pub detail: Option<f32>,
    pub density: Option<f32>,
    pub stretch: Option<f32>,
    pub shear: Option<f32>,
    pub bend: Option<f32>,
    pub thickness: Option<f32>,
    pub friction: Option<f32>,
    /// Share of the velocity lost per second.
    pub damping: Option<f32>,
    /// Solver steps per frame (`None` = from the mesh size, so that stretch stays small).
    pub substeps: Option<u32>,
    /// Collides with itself (default true).
    pub no_self: bool,
}

impl Cloth {
    /// Preset values with this cloth's overrides.
    pub fn values(&self) -> FabricValues {
        let p = self.fabric.values();
        FabricValues {
            density: self.density.unwrap_or(p.density),
            stretch: self.stretch.unwrap_or(p.stretch),
            shear: self.shear.unwrap_or(p.shear),
            bend: self.bend.unwrap_or(p.bend),
            thickness: self.thickness.unwrap_or(p.thickness),
            friction: self.friction.unwrap_or(p.friction),
        }
    }
}

/// Joint types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JointKind {
    Fixed,
    /// Turns about `axis`.
    Hinge,
    /// Turns freely about `at`.
    Ball,
    /// Slides along `axis`.
    Slider,
    /// Pulls the two anchors to `length` apart.
    Spring,
}

impl JointKind {
    /// `.kiln` spelling, in enum order.
    pub const NAMES: [&'static str; 5] = ["fixed", "hinge", "ball", "slider", "spring"];
    pub const ALL: [JointKind; 5] = [
        JointKind::Fixed,
        JointKind::Hinge,
        JointKind::Ball,
        JointKind::Slider,
        JointKind::Spring,
    ];
    /// ```
    /// assert_eq!(kiln_ir::phys::JointKind::Hinge.name(), "hinge");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// A joint between the object it is written on and `to`. Anchors and axis are world space at the start frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub kind: JointKind,
    /// The other body (`None` = the world).
    pub to: Option<Id>,
    /// Joint point (`None` = this object's origin).
    pub at: Option<[f32; 3]>,
    /// Spring: the anchor on `to` (`None` = the origin of `to`, or `at` for the world).
    pub at2: Option<[f32; 3]>,
    pub axis: [f32; 3],
    /// Hinge: rad; slider: m.
    pub limits: Option<[f32; 2]>,
    /// Spring rest length, m (`None` = the start distance).
    pub length: Option<f32>,
    /// Spring stiffness, N/m.
    pub stiffness: f32,
    /// Spring damping, N·s/m.
    pub damping: f32,
    /// The two bodies also collide with each other.
    pub collide: bool,
}

impl Joint {
    /// ```
    /// use kiln_ir::phys::{Joint, JointKind};
    /// assert_eq!(Joint::new(JointKind::Hinge).axis, [0.0, 0.0, 1.0]);
    /// ```
    pub fn new(kind: JointKind) -> Joint {
        Joint {
            kind,
            to: None,
            at: None,
            at2: None,
            axis: [0.0, 0.0, 1.0],
            limits: None,
            length: None,
            stiffness: 100.0,
            damping: 1.0,
            collide: false,
        }
    }
}

impl crate::Scene {
    /// The scene has something to simulate (a body, cloth or joint).
    ///
    /// ```
    /// assert!(!kiln_ir::Scene::new("s").has_phys());
    /// ```
    pub fn has_phys(&self) -> bool {
        self.objects.iter().any(|o| o.phys.is_some())
    }
    /// Renderers need this scene baked first (`kiln_io::phys::lowered`): it has physics, `code` blocks or things with
    /// `move` lines (cameras get their keys from every reader).
    ///
    /// ```
    /// assert!(!kiln_ir::Scene::new("s").needs_bake());
    /// ```
    pub fn needs_bake(&self) -> bool {
        self.has_phys() || !self.code.is_empty() || self.things_move()
    }
}
