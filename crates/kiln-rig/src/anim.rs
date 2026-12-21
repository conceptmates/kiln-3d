// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyframed channels: per-bone loc / rotation / scale curves and shape-key values, constant or
//! linear interpolation (what the surveyed rigs use). Bézier curves are a gap.

use crate::rig::{Channel, Rot};

/// Interpolation between keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interp {
    Constant,
    Linear,
}

/// One float curve: sorted (frame, value) keys. Before the first / after the last key the value is
/// held (Blender's constant extrapolation).
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub keys: Vec<(f32, f32)>,
    pub interp: Interp,
}

impl Curve {
    pub fn eval(&self, frame: f32) -> f32 {
        let k = &self.keys;
        match k.len() {
            0 => 0.0,
            _ if frame <= k[0].0 => k[0].1,
            n if frame >= k[n - 1].0 => k[n - 1].1,
            _ => {
                let i = k.partition_point(|p| p.0 <= frame) - 1;
                let (a, b) = (k[i], k[i + 1]);
                match self.interp {
                    Interp::Constant => a.1,
                    Interp::Linear => {
                        let t = (frame - a.0) / (b.0 - a.0);
                        a.1 + t * (b.1 - a.1)
                    }
                }
            }
        }
    }
}

/// Which channel property a curve drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    Loc(u8),
    /// Euler XYZ components or quaternion w,x,y,z (index 0..3) or axis-angle (angle, x, y, z).
    Rot(u8),
    Scale(u8),
}

/// A curve bound to a bone channel.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneCurve {
    pub bone: usize,
    pub prop: Prop,
    pub curve: Curve,
}

/// Evaluate bone curves over rest channels (`base`) at a frame.
pub fn eval_channels(base: &[Channel], curves: &[BoneCurve], frame: f32) -> Vec<Channel> {
    let mut out = base.to_vec();
    for c in curves {
        let Some(ch) = out.get_mut(c.bone) else {
            continue;
        };
        let v = c.curve.eval(frame);
        match c.prop {
            Prop::Loc(i) => ch.loc[i.min(2) as usize] = v,
            Prop::Scale(i) => ch.scale[i.min(2) as usize] = v,
            Prop::Rot(i) => match &mut ch.rot {
                Rot::Euler(e, _) => e[i.min(2) as usize] = v,
                Rot::Quat(q) => q[i.min(3) as usize] = v,
                Rot::AxisAngle(ax, an) => {
                    if i == 0 {
                        *an = v
                    } else {
                        ax[(i - 1).min(2) as usize] = v
                    }
                }
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_and_hold() {
        let c = Curve {
            keys: vec![(1.0, 0.0), (3.0, 2.0)],
            interp: Interp::Linear,
        };
        assert_eq!(c.eval(0.0), 0.0);
        assert_eq!(c.eval(2.0), 1.0);
        assert_eq!(c.eval(9.0), 2.0);
    }
}
