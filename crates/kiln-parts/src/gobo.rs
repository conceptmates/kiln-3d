// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The card in front of a lamp that turns its light into light through a window, blinds or leaves (a gobo).
//!
//! After Angelo's `light_shape.py` (Hyperbond Studio, GPL-2.0-or-later). Changed for Kiln in 2026: the idea of a card on the
//! lamp's axis at 15 % of the way, with a wall around the window, is Angelo's; here the pattern is geometry instead of a
//! cut-out texture, the sheets are one-sided, and a box around the lamp replaces the fitted beam.
//!
//! Open sheets that look at the lamp (+Z): shadow rays stop at them, everything that comes from behind passes. The opening is
//! 1 high with its middle at the origin; the lamp is at z=1 (the card is scaled by its distance).
use crate::build::{Slot, B};
use crate::feather::Rng;
use crate::params::{choice, ParamSpec, Params};
use sculta_core::math::Vec3;
use sculta_core::PolyMesh;

pub const PARAMS: &[ParamSpec] = &[
    choice("kind", "window", &["window", "blinds", "leaves"], "what the light falls through"),
    choice("wall", "box", &["box", "flat"], "box: a small house around a lamp; flat: a wide wall for a sun"),
];
pub const SLOTS: &[Slot] = &[Slot::new("card", [0.0; 3], 1.0)];

/// How far a wall reaches to each side for a sun.
const WIDE: f64 = 6.0;
/// The back of the box, behind the lamp.
const BACK: f64 = 1.12;

struct Sheets(PolyMesh);

impl Sheets {
    fn face(&mut self, p: &[[f64; 3]]) {
        let v: Vec<_> = p.iter().map(|p| self.0.add_vert(Vec3::new(p[0], p[1], p[2]))).collect();
        self.0.add_face(v, 0, Some("card"));
        if let Some(f) = self.0.faces.last_mut() {
            f.uvs = p.iter().map(|p| [p[0] as f32 + 0.5, p[1] as f32 + 0.5]).collect();
        }
    }

    fn rect(&mut self, [x0, x1]: [f64; 2], [y0, y1]: [f64; 2]) {
        if x1 - x0 > 1e-6 && y1 - y0 > 1e-6 {
            self.face(&[[x0, y0, 0.0], [x1, y0, 0.0], [x1, y1, 0.0], [x0, y1, 0.0]]);
        }
    }

    /// The wall around an opening `w` wide, out to `o`; as a box it has sides and a back.
    fn wall(&mut self, w: f64, o: f64, boxed: bool) {
        let x = w / 2.0;
        self.rect([-o, -x], [-o, o]);
        self.rect([x, o], [-o, o]);
        self.rect([-x, x], [0.5, o]);
        self.rect([-x, x], [-o, -0.5]);
        if boxed {
            let t = BACK;
            self.face(&[[-o, -o, t], [-o, -o, 0.0], [-o, o, 0.0], [-o, o, t]]);
            self.face(&[[o, -o, 0.0], [o, -o, t], [o, o, t], [o, o, 0.0]]);
            self.face(&[[-o, -o, t], [o, -o, t], [o, -o, 0.0], [-o, -o, 0.0]]);
            self.face(&[[-o, o, 0.0], [o, o, 0.0], [o, o, t], [-o, o, t]]);
            self.face(&[[-o, -o, t], [-o, o, t], [o, o, t], [o, -o, t]]);
        }
    }
}

/// 2 x 3 panes with bars of 5 %.
fn window(m: &mut Sheets, w: f64) {
    const BAR: f64 = 0.025;
    m.rect([-BAR, BAR], [-0.5, 0.5]);
    for y in [-1.0 / 6.0, 1.0 / 6.0] {
        for x in [[-w / 2.0, -BAR], [BAR, w / 2.0]] {
            m.rect(x, [y - BAR, y + BAR]);
        }
    }
}

/// 11 slats, half open.
fn blinds(m: &mut Sheets, w: f64) {
    let p = 1.0 / 11.0;
    for i in 0..11 {
        let y = -0.5 + p * (f64::from(i) + 0.5);
        m.rect([-w / 2.0, w / 2.0], [y - p / 4.0, y + p / 4.0]);
    }
}

/// 26 twigs of 5 to 8 pointed leaves.
fn leaves(m: &mut Sheets) {
    const SIZE: f64 = 1.15;
    let mut r = Rng::new(887);
    let mut u = |a: f64, b: f64| a + (b - a) * r.u();
    for _ in 0..26 {
        let a = u(0.0, std::f64::consts::TAU);
        let d = SIZE / 2.0 * u(0.0, 1.0).sqrt() * 1.15;
        let way = u(-1.2, 0.2) + if u(0.0, 1.0) < 0.5 { std::f64::consts::PI } else { 0.0 };
        let (at, z) = ([d * a.cos(), d * a.sin()], u(-0.12, 0.12));
        let n = u(5.0, 8.99) as usize;
        let long = SIZE * u(0.085, 0.12);
        for i in 0..n {
            let t = i as f64 / (n - 1) as f64 * long * 2.6;
            let side = if i + 1 == n { 0.0 } else { u(0.6, 1.1) * if i % 2 == 1 { 1.0 } else { -1.0 } };
            let (l, turn, tilt) = (long * u(0.8, 1.15), way + side, u(0.45, 1.0));
            let (s, c) = turn.sin_cos();
            let p = [(0.0, 0.0), (0.3, -0.5), (0.65, -0.42), (1.0, 0.0), (0.65, 0.42), (0.3, 0.5)].map(|(x, y)| {
                let (x, y) = (x * l, y * long * 0.55 * tilt);
                [at[0] + way.cos() * t + x * c - y * s, at[1] + way.sin() * t + x * s + y * c, z]
            });
            m.face(&p);
        }
    }
}

pub fn gobo(p: &Params, b: &mut B) -> Result<(), String> {
    let mut m = Sheets(PolyMesh::new());
    let boxed = p.s("wall") == "box";
    let wall = |w: f64, o: f64, m: &mut Sheets| m.wall(w, if boxed { o } else { WIDE }, boxed);
    match p.s("kind") {
        "window" => {
            wall(0.85, 0.65, &mut m);
            window(&mut m, 0.85);
        }
        "blinds" => {
            wall(1.15, 0.75, &mut m);
            blinds(&mut m, 1.15);
        }
        _ => leaves(&mut m),
    }
    m.0.materials = SLOTS.iter().map(Slot::material).collect();
    b.sheet(m.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Every sheet looks at the lamp, the opening is 1 high, and the same words give the same bytes.
    #[test]
    fn sheets_look_at_the_lamp() {
        for kind in ["window", "blinds", "leaves"] {
            for wall in ["box", "flat"] {
                let make = || crate::make("gobo", &[("kind".into(), kind.into()), ("wall".into(), wall.into())]).unwrap();
                let m = make();
                assert_eq!(m.glb().unwrap(), make().glb().unwrap());
                assert_eq!(m.slots, ["card"]);
                let lamp = sculta_core::math::Vec3::new(0.0, 0.0, 1.0);
                let mut tris = 0;
                for f in &m.mesh.faces {
                    let p: Vec<_> = f.verts.iter().map(|v| m.mesh.verts[*v as usize]).collect();
                    let n = (p[1] - p[0]).cross(p[2] - p[0]);
                    assert!(n.dot(lamp - p[0]) > 0.0, "{kind} {wall}: {p:?}");
                    tris += p.len() - 2;
                }
                let b = m.mesh.aabb();
                match (kind, wall) {
                    ("leaves", _) => assert!((500..900).contains(&tris) && b.max.x < 1.0 && b.min.x > -1.0, "{tris}"),
                    (_, "box") => assert!(b.max.z == 1.12 && b.max.x < 0.8 && b.min.z == 0.0),
                    _ => assert!(b.max.x == 6.0 && b.max.z == 0.0),
                }
            }
        }
        assert!(!crate::list_text().contains("gobo"));
    }
}
