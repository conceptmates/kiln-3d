// SPDX-FileCopyrightText: 2011-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Random Value formulas ported from Blender 5.3.1:
// source/blender/nodes/function/nodes/node_fn_random_value.cc; math operations follow
// source/blender/nodes/NOD_math_functions.hh (safe division, power, modulo).
//! Fields: per-element functions (Blender's field inputs and function nodes) evaluated on a
//! geometry domain.
use crate::geom::{add, cross, dot, len, mul, norm, sub, Attrs, Col, V3};
use crate::hash::{hash2, hash3, to_01};

/// Random Value data type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RandTy {
    Float,
    Vector,
    Int,
    Bool,
}

/// A field expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    F(f32),
    I(i32),
    V(V3),
    B(bool),
    Position,
    Normal,
    Index,
    /// The `id` attribute, else the index (Blender's ID input).
    Id,
    /// A named attribute (anonymous outputs are `node.socket`).
    Attr(String),
    Random {
        ty: RandTy,
        min: Box<Field>,
        max: Box<Field>,
        prob: Box<Field>,
        id: Box<Field>,
        seed: Box<Field>,
    },
    Math(String, Box<[Field; 3]>),
    VMath(String, Box<[Field; 3]>),
    /// Vector math outputs a float (dot, length, distance).
    VMathF(String, Box<[Field; 3]>),
    Combine(Box<[Field; 3]>),
    Separate(Box<Field>, u8),
    /// More functions of values.
    Call(crate::more::Op, Vec<Field>),
}

/// Domain data a field is evaluated on.
pub struct Ctx<'a> {
    pub n: usize,
    pub pos: &'a [V3],
    /// Normals of the domain (vertex normals of a mesh), if any.
    pub normal: Option<&'a [V3]>,
    pub attrs: &'a Attrs,
}

/// Math operations (`math op=`).
pub const MATH_OPS: &[&str] = &[
    "add", "sub", "mul", "div", "madd", "pow", "log", "sqrt", "abs", "min", "max", "lt", "gt",
    "sign", "round", "floor", "ceil", "fract", "mod", "fmod", "wrap", "snap", "sin", "cos", "tan",
    "rad", "deg",
];
/// Vector math operations (`vmath op=`); dot, length and distance output `value`.
pub const VMATH_OPS: &[&str] = &[
    "add",
    "sub",
    "mul",
    "div",
    "scale",
    "cross",
    "dot",
    "length",
    "distance",
    "normalize",
    "min",
    "max",
    "abs",
    "floor",
    "fract",
];

fn math(op: &str, a: f32, b: f32, c: f32) -> f32 {
    match op {
        "add" => a + b,
        "sub" => a - b,
        "mul" => a * b,
        "div" => {
            if b == 0.0 {
                0.0
            } else {
                a / b
            }
        }
        "madd" => a * b + c,
        "pow" => {
            if a < 0.0 && b != b.trunc() {
                0.0
            } else {
                a.powf(b)
            }
        }
        "log" => {
            if a > 0.0 && b > 0.0 {
                a.ln() / b.ln()
            } else {
                0.0
            }
        }
        "sqrt" => {
            if a > 0.0 {
                a.sqrt()
            } else {
                0.0
            }
        }
        "abs" => a.abs(),
        "min" => a.min(b),
        "max" => a.max(b),
        "lt" => f32::from(a < b),
        "gt" => f32::from(a > b),
        "sign" => {
            if a > 0.0 {
                1.0
            } else if a < 0.0 {
                -1.0
            } else {
                0.0
            }
        }
        "round" => (a + 0.5).floor(),
        "floor" => a.floor(),
        "ceil" => a.ceil(),
        "fract" => a - a.floor(),
        "mod" => {
            if b == 0.0 {
                0.0
            } else {
                a % b
            }
        }
        "fmod" => {
            if b == 0.0 {
                0.0
            } else {
                a - (a / b).floor() * b
            }
        }
        "wrap" => {
            let r = b - c;
            if r == 0.0 {
                c
            } else {
                a - r * ((a - c) / r).floor()
            }
        }
        "snap" => {
            if b == 0.0 {
                0.0
            } else {
                (a / b).floor() * b
            }
        }
        "sin" => a.sin(),
        "cos" => a.cos(),
        "tan" => a.tan(),
        // Clamp node: value, min, max
        "clamp" => a.max(b).min(c),
        "rad" => a.to_radians(),
        "deg" => a.to_degrees(),
        _ => 0.0,
    }
}

fn vmath(op: &str, a: V3, b: V3, s: f32) -> V3 {
    let cw = |f: &dyn Fn(f32, f32) -> f32| [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])];
    match op {
        "add" => add(a, b),
        "sub" => sub(a, b),
        "mul" => cw(&|x, y| x * y),
        "div" => cw(&|x, y| if y == 0.0 { 0.0 } else { x / y }),
        "scale" => mul(a, s),
        "cross" => cross(a, b),
        "normalize" => norm(a),
        "min" => cw(&|x, y| x.min(y)),
        "max" => cw(&|x, y| x.max(y)),
        "abs" => a.map(f32::abs),
        "floor" => a.map(f32::floor),
        "fract" => a.map(|x| x - x.floor()),
        _ => [0.0; 3],
    }
}

fn vmath_f(op: &str, a: V3, b: V3) -> f32 {
    match op {
        "dot" => dot(a, b),
        "length" => len(a),
        "distance" => len(sub(a, b)),
        _ => 0.0,
    }
}

/// Float view of a column (Blender's implicit conversions: vector -> average).
pub fn as_f(c: Col) -> Vec<f32> {
    match c {
        Col::F(v) => v,
        Col::I(v) => v.into_iter().map(|x| x as f32).collect(),
        Col::B(v) => v.into_iter().map(|x| f32::from(u8::from(x))).collect(),
        Col::V(v) => v.into_iter().map(|x| (x[0] + x[1] + x[2]) / 3.0).collect(),
    }
}

/// Vector view (float -> splat).
pub fn as_v(c: Col) -> Vec<V3> {
    match c {
        Col::V(v) => v,
        o => as_f(o).into_iter().map(|x| [x, x, x]).collect(),
    }
}

/// Int view (float -> rounded like Blender's float-to-int conversion: truncation).
pub fn as_i(c: Col) -> Vec<i32> {
    match c {
        Col::I(v) => v,
        Col::B(v) => v.into_iter().map(i32::from).collect(),
        o => as_f(o).into_iter().map(|x| x as i32).collect(),
    }
}

/// Bool view (non-zero).
pub fn as_b(c: Col) -> Vec<bool> {
    match c {
        Col::B(v) => v,
        Col::I(v) => v.into_iter().map(|x| x != 0).collect(),
        o => as_f(o).into_iter().map(|x| x != 0.0).collect(),
    }
}

impl Field {
    /// Single value (no per-element input), if constant.
    pub fn is_const(&self) -> bool {
        matches!(self, Field::F(_) | Field::I(_) | Field::V(_) | Field::B(_))
    }

    /// Evaluate on `cx` (length `cx.n`).
    pub fn eval(&self, cx: &Ctx) -> Col {
        let n = cx.n;
        match self {
            Field::F(v) => Col::F(vec![*v; n]),
            Field::I(v) => Col::I(vec![*v; n]),
            Field::V(v) => Col::V(vec![*v; n]),
            Field::B(v) => Col::B(vec![*v; n]),
            Field::Position => Col::V(cx.pos.to_vec()),
            Field::Normal => Col::V(match cx.normal {
                Some(nr) => nr.to_vec(),
                None => vec![[0.0, 0.0, 1.0]; n],
            }),
            Field::Index => Col::I((0..n as i32).collect()),
            Field::Id => match cx.attrs.get("id") {
                Some(Col::I(v)) if v.len() == n => Col::I(v.clone()),
                _ => Col::I((0..n as i32).collect()),
            },
            Field::Attr(name) => match cx.attrs.get(name) {
                Some(c) if c.len() == n => c.clone(),
                _ => Col::F(vec![0.0; n]),
            },
            Field::Random {
                ty,
                min,
                max,
                prob,
                id,
                seed,
            } => {
                let ids = as_i(id.eval(cx));
                let seeds = as_i(seed.eval(cx));
                match ty {
                    RandTy::Float => {
                        let (lo, hi) = (as_f(min.eval(cx)), as_f(max.eval(cx)));
                        Col::F(
                            (0..n)
                                .map(|i| {
                                    let v = to_01(hash2(seeds[i] as u32, ids[i] as u32));
                                    v * (hi[i] - lo[i]) + lo[i]
                                })
                                .collect(),
                        )
                    }
                    RandTy::Vector => {
                        let (lo, hi) = (as_v(min.eval(cx)), as_v(max.eval(cx)));
                        Col::V(
                            (0..n)
                                .map(|i| {
                                    let (s, d) = (seeds[i] as u32, ids[i] as u32);
                                    let r = [0u32, 1, 2].map(|k| to_01(hash3(s, d, k)));
                                    [0, 1, 2].map(|k| r[k] * (hi[i][k] - lo[i][k]) + lo[i][k])
                                })
                                .collect(),
                        )
                    }
                    RandTy::Int => {
                        let (lo, hi) = (as_i(min.eval(cx)), as_i(max.eval(cx)));
                        Col::I(
                            (0..n)
                                .map(|i| {
                                    let (mut a, mut b) = (lo[i], hi[i]);
                                    if a > b {
                                        std::mem::swap(&mut a, &mut b);
                                    }
                                    let h = hash2(ids[i] as u32, seeds[i] as u32);
                                    let range = (b as u32).wrapping_sub(a as u32).wrapping_add(1);
                                    let m = if range == 0 { h } else { h % range };
                                    (a as u32).wrapping_add(m) as i32
                                })
                                .collect(),
                        )
                    }
                    RandTy::Bool => {
                        let p = as_f(prob.eval(cx));
                        Col::B(
                            (0..n)
                                .map(|i| to_01(hash2(ids[i] as u32, seeds[i] as u32)) <= p[i])
                                .collect(),
                        )
                    }
                }
            }
            Field::Math(op, a) => {
                let (x, y, z) = (
                    as_f(a[0].eval(cx)),
                    as_f(a[1].eval(cx)),
                    as_f(a[2].eval(cx)),
                );
                Col::F((0..n).map(|i| math(op, x[i], y[i], z[i])).collect())
            }
            Field::VMath(op, a) => {
                let (x, y, s) = (
                    as_v(a[0].eval(cx)),
                    as_v(a[1].eval(cx)),
                    as_f(a[2].eval(cx)),
                );
                Col::V((0..n).map(|i| vmath(op, x[i], y[i], s[i])).collect())
            }
            Field::VMathF(op, a) => {
                let (x, y) = (as_v(a[0].eval(cx)), as_v(a[1].eval(cx)));
                Col::F((0..n).map(|i| vmath_f(op, x[i], y[i])).collect())
            }
            Field::Combine(a) => {
                let (x, y, z) = (
                    as_f(a[0].eval(cx)),
                    as_f(a[1].eval(cx)),
                    as_f(a[2].eval(cx)),
                );
                Col::V((0..n).map(|i| [x[i], y[i], z[i]]).collect())
            }
            Field::Call(op, a) => crate::more::call(op, a.iter().map(|f| f.eval(cx)).collect(), n),
            Field::Separate(v, k) => {
                let v = as_v(v.eval(cx));
                Col::F(v.into_iter().map(|x| x[*k as usize]).collect())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_int_in_range_and_bool_rate() {
        let attrs = Attrs::new();
        let pos = vec![[0.0; 3]; 1000];
        let cx = Ctx {
            n: 1000,
            pos: &pos,
            normal: None,
            attrs: &attrs,
        };
        let r = Field::Random {
            ty: RandTy::Int,
            min: Box::new(Field::I(2)),
            max: Box::new(Field::I(5)),
            prob: Box::new(Field::F(0.5)),
            id: Box::new(Field::Index),
            seed: Box::new(Field::I(0)),
        };
        let v = as_i(r.eval(&cx));
        assert!(v.iter().all(|x| (2..=5).contains(x)));
        let b = Field::Random {
            ty: RandTy::Bool,
            min: Box::new(Field::F(0.0)),
            max: Box::new(Field::F(1.0)),
            prob: Box::new(Field::F(0.3)),
            id: Box::new(Field::Index),
            seed: Box::new(Field::I(1)),
        };
        let k = as_b(b.eval(&cx)).iter().filter(|x| **x).count();
        assert!((250..350).contains(&k), "{k}");
    }
}
