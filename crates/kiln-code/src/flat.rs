//! Vertex code without the sandbox: code that is only arithmetic (after functions are put in place, short loops
//! written out and `if` turned into a choice) becomes a [`Program`] of the expression language, which works on 64
//! vertices at a time. It cannot loop, fail or use more memory, so it needs no limits. Anything else (a loop of
//! unknown length, a growing list, `rand`) stays WebAssembly.
//!
//! Which of the two runs depends only on the text, never on the data, the machine or the load. Numbers are `f32`
//! here and `f64` there; the results are stored as `f32` in both.
use crate::check::*;
use crate::gen::ATTRS;
use kiln_ir::expr::{self, Assign, Ast, Program, Stmt};
use std::collections::HashMap;

/// Vertices per step.
const LANES: usize = 64;
/// Most values made while writing loops and functions out.
const BUDGET: usize = 4000;

/// Vertex code as a straight list of operations.
pub struct Flat {
    prog: Program,
    /// Slot index and column (`None`: the same number or vector for all vertices).
    vars: Vec<(usize, Option<usize>)>,
    /// Index into the variables of `i`, if read.
    index: Option<usize>,
    /// Columns written.
    cols: Vec<usize>,
}

/// A value while compiling.
#[derive(Clone, PartialEq)]
enum X {
    A(Ast),
    /// List or record of known length.
    Many(Vec<X>),
}

struct Cx<'a> {
    p: &'a Prog,
    env: HashMap<V, X>,
    out: Vec<Stmt>,
    depth: usize,
}

/// `None` anywhere: this code needs the sandbox.
type O<T> = Option<T>;

fn call(f: &str, a: Vec<Ast>) -> Ast {
    Ast::Call(f.into(), a, 0)
}
fn part(a: &Ast, k: u8) -> Ast {
    Ast::Part(Box::new(a.clone()), k, 0)
}
fn number(x: &X) -> O<f64> {
    match x {
        X::A(Ast::Num(v)) => Some(*v),
        _ => None,
    }
}
fn lower_case(d: impl std::fmt::Debug) -> String {
    format!("{d:?}").to_lowercase()
}
fn returns(c: &[C]) -> bool {
    c.iter().any(|c| match c {
        C::Return(_) => true,
        C::If(_, a, b) => returns(a) || returns(b),
        C::Range(.., b) | C::Each(.., b) | C::While(_, b) => returns(b),
        _ => false,
    })
}

impl Cx<'_> {
    /// Give a value a name, so using it twice does not make it twice.
    fn keep(&mut self, a: Ast) -> O<Ast> {
        if matches!(a, Ast::Num(_) | Ast::Name(..)) {
            return Some(a);
        }
        if self.out.len() >= BUDGET {
            return None;
        }
        let name = format!("_{}", self.out.len());
        self.out.push(Stmt {
            name: name.clone(),
            col: 0,
            assign: Assign::Set,
            value: a,
            value_col: 0,
        });
        Some(Ast::Name(name, 0))
    }
    fn hold(&mut self, x: X) -> O<X> {
        Some(match x {
            X::A(a) => X::A(self.keep(a)?),
            X::Many(v) => X::Many(v.into_iter().map(|x| self.hold(x)).collect::<O<_>>()?),
        })
    }
    fn vec(&self, t: T) -> bool {
        shape(&self.p.tys, t) == Shape::Vec
    }
    fn a(&mut self, n: &N) -> O<Ast> {
        match self.x(n)? {
            X::A(a) => Some(a),
            X::Many(_) => None,
        }
    }
    fn args(&mut self, v: &[N]) -> O<Vec<Ast>> {
        v.iter().map(|n| self.a(n)).collect()
    }
    fn m2(op: M2, a: Ast, b: Ast) -> Ast {
        match (op, &a, &b) {
            (M2::Add, Ast::Num(x), Ast::Num(y)) => Ast::Num(x + y),
            (M2::Sub, Ast::Num(x), Ast::Num(y)) => Ast::Num(x - y),
            (M2::Mul, Ast::Num(x), Ast::Num(y)) => Ast::Num(x * y),
            _ => call(&lower_case(op), vec![a, b]),
        }
    }
    fn unset(&self, v: V) -> O<X> {
        match shape(&self.p.tys, self.p.funcs[v >> 16].vars[v & 0xffff].t) {
            Shape::Num => Some(X::A(Ast::Num(0.0))),
            Shape::Vec => Some(X::A(call("vec3", vec![Ast::Num(0.0); 3]))),
            _ => None,
        }
    }
    fn select(&mut self, q: &Ast, a: X, b: X) -> O<X> {
        if a == b {
            return Some(a);
        }
        match (a, b) {
            (X::A(a), X::A(b)) => Some(X::A(self.keep(call("select", vec![q.clone(), a, b]))?)),
            (X::Many(a), X::Many(b)) if a.len() == b.len() => Some(X::Many(
                a.into_iter()
                    .zip(b)
                    .map(|(a, b)| self.select(q, a, b))
                    .collect::<O<_>>()?,
            )),
            _ => None,
        }
    }
    fn x(&mut self, n: &N) -> O<X> {
        let vector = self.vec(n.t);
        Some(X::A(match &n.k {
            K::Num(v) => Ast::Num(*v),
            K::Vec(v) => call("vec3", self.args(v)?),
            K::Splat(a) => {
                let a = self.a(a)?;
                let a = self.keep(a)?;
                call("vec3", vec![a.clone(), a.clone(), a])
            }
            K::Var(v) => match self.env.get(v) {
                Some(x) => return Some(x.clone()),
                None => return self.unset(*v),
            },
            K::M1(op, a) => {
                let a = self.a(a)?;
                match (op, &a) {
                    (M1::Neg, Ast::Num(v)) => Ast::Num(-v),
                    (M1::Rad, _) => call("mul", vec![a, Ast::Num(std::f64::consts::PI / 180.0)]),
                    (M1::Deg, _) => call("mul", vec![a, Ast::Num(180.0 / std::f64::consts::PI)]),
                    _ => call(&lower_case(op), vec![a]),
                }
            }
            K::M2(op, a, b) => {
                let (a, b) = (self.a(a)?, self.a(b)?);
                Self::m2(*op, a, b)
            }
            K::M3(op, v) => call(&lower_case(op), self.args(&v[..])?),
            K::Vf(op, v) => call(&lower_case(op), self.args(v)?),
            K::Host(h, v) => {
                let a = self.args(v)?;
                // the octaves are one number for all vertices
                if *h == Host::Fbm && a.len() > 1 && !matches!(a[1], Ast::Num(_)) {
                    return None;
                }
                call(&lower_case(h), a)
            }
            K::And(a, b) => call("and", vec![self.a(a)?, self.a(b)?]),
            K::Or(a, b) => call("or", vec![self.a(a)?, self.a(b)?]),
            K::Cond(q, a, b) => {
                let q = self.a(q)?;
                let q = self.keep(q)?;
                let (a, b) = (self.x(a)?, self.x(b)?);
                return self.select(&q, a, b);
            }
            K::Swiz(a, ix) => {
                let a = self.a(a)?;
                let a = self.keep(a)?;
                if vector {
                    call(
                        "vec3",
                        (0..3)
                            .map(|k| ix.get(k).map_or(Ast::Num(0.0), |i| part(&a, *i)))
                            .collect(),
                    )
                } else {
                    part(&a, ix[0])
                }
            }
            K::Comp(a, i) => {
                let (a, i) = (self.a(a)?, number(&self.x(i)?)?);
                (0.0..3.0).contains(&i).then(|| part(&a, i as u8))?
            }
            K::List(v) | K::Rec(v) => {
                let v: O<Vec<X>> = v.iter().map(|n| self.x(n)).collect();
                return Some(X::Many(v?));
            }
            K::Field(a, k) => match self.x(a)? {
                X::Many(v) => return v.get(*k).cloned(),
                X::A(_) => return None,
            },
            K::Index(a, i) => {
                let (X::Many(v), i) = (self.x(a)?, number(&self.x(i)?)?) else {
                    return None;
                };
                let i = if i < 0.0 { i + v.len() as f64 } else { i };
                return if i >= 0.0 {
                    v.get(i as usize).cloned()
                } else {
                    None
                };
            }
            K::Count(a) => match self.x(a)? {
                X::Many(v) => Ast::Num(v.len() as f64),
                X::A(_) => return None,
            },
            K::Call(f, v) => {
                let f = &self.p.funcs[*f];
                self.depth += 1;
                if self.depth > 16 {
                    return None;
                }
                for (v, n) in f.params.iter().zip(v) {
                    let x = self.x(n)?;
                    let x = self.hold(x)?;
                    self.env.insert(*v, x);
                }
                let r = self.run(&f.body.iter().collect::<Vec<_>>())??;
                self.depth -= 1;
                return Some(r);
            }
            _ => return None,
        }))
    }
    /// Statements up to a `return`; its value.
    fn run(&mut self, c: &[&C]) -> O<O<X>> {
        for (at, s) in c.iter().enumerate() {
            if self.out.len() >= BUDGET {
                return None;
            }
            match s {
                C::Set(L::Var(v), sw, op, n) => {
                    let new = self.x(n)?;
                    let old = |s: &Self| s.env.get(v).cloned().or_else(|| s.unset(*v));
                    let r = if sw.is_empty() {
                        match (op, new) {
                            (None, x) => x,
                            (Some(op), X::A(b)) => {
                                let X::A(a) = old(self)? else { return None };
                                X::A(Self::m2(*op, a, b))
                            }
                            _ => return None,
                        }
                    } else {
                        let (X::A(a), X::A(b)) = (old(self)?, new) else {
                            return None;
                        };
                        let one = |k: u8| match (sw.contains(&k), op) {
                            (false, _) => part(&a, k),
                            (true, None) => b.clone(),
                            (true, Some(op)) => Self::m2(*op, part(&a, k), b.clone()),
                        };
                        X::A(call("vec3", (0..3).map(one).collect()))
                    };
                    let r = self.hold(r)?;
                    self.env.insert(*v, r);
                }
                C::If(q, a, b) => {
                    let q = self.a(q)?;
                    let q = self.keep(q)?;
                    // with a return inside, the rest belongs to both sides
                    let ends = returns(a) || returns(b);
                    let rest = if ends { &c[at + 1..] } else { &[] };
                    let side = |s: &mut Self, b: &[C]| -> O<(O<X>, HashMap<V, X>)> {
                        let was = s.env.clone();
                        let r = s.run(&b.iter().chain(rest.iter().copied()).collect::<Vec<_>>())?;
                        Some((r, std::mem::replace(&mut s.env, was)))
                    };
                    let (ra, ea) = side(self, a)?;
                    let (rb, eb) = side(self, b)?;
                    let mut keys: Vec<V> = ea.keys().chain(eb.keys()).copied().collect();
                    keys.sort();
                    keys.dedup();
                    for k in keys {
                        let get = |e: &HashMap<V, X>| e.get(&k).cloned().or_else(|| self.unset(k));
                        // a value of one side only, that has no default: reading it later needs the sandbox
                        match (get(&ea), get(&eb)) {
                            (Some(a), Some(b)) => {
                                let x = self.select(&q, a, b)?;
                                self.env.insert(k, x);
                            }
                            _ => {
                                self.env.remove(&k);
                            }
                        }
                    }
                    if ends {
                        return Some(match (ra, rb) {
                            (Some(a), Some(b)) => Some(self.select(&q, a, b)?),
                            (None, None) => None,
                            _ => return None,
                        });
                    }
                }
                C::Range(v, a, z, step, incl, b) if !returns(b) => {
                    let (a, z, st) = (
                        number(&self.x(a)?)?,
                        number(&self.x(z)?)?,
                        number(&self.x(step)?)?,
                    );
                    let n = (z - a) / st;
                    let n = if *incl {
                        (n + 1e-9).floor() + 1.0
                    } else {
                        (n - 1e-9).ceil()
                    };
                    if st == 0.0 || n.is_nan() || n > 64.0 {
                        return None;
                    }
                    for k in 0..n.max(0.0) as usize {
                        self.env.insert(*v, X::A(Ast::Num(a + k as f64 * st)));
                        self.run(&b.iter().collect::<Vec<_>>())?;
                    }
                }
                C::Each(i, v, l, b) if !returns(b) => {
                    let X::Many(l) = self.x(l)? else { return None };
                    let X::Many(l) = self.hold(X::Many(l))? else {
                        return None;
                    };
                    for (k, x) in l.into_iter().enumerate() {
                        self.env.insert(*i, X::A(Ast::Num(k as f64)));
                        self.env.insert(*v, x);
                        self.run(&b.iter().collect::<Vec<_>>())?;
                    }
                }
                C::Return(None) => return Some(None),
                C::Return(Some(n)) => {
                    let x = self.x(n)?;
                    return Some(Some(self.hold(x)?));
                }
                _ => return None,
            }
        }
        Some(None)
    }
}

impl Flat {
    /// `None`: it needs the sandbox.
    pub fn new(p: &Prog) -> Option<Flat> {
        let mut cx = Cx {
            p,
            env: HashMap::new(),
            out: vec![],
            depth: 0,
        };
        let names: Vec<String> = (0..p.slots.len()).map(|i| format!("s{i}")).collect();
        for (s, n) in p.slots.iter().zip(&names) {
            cx.env.insert(s.var, X::A(Ast::Name(n.clone(), 0)));
        }
        cx.run(&p.funcs[0].body.iter().collect::<Vec<_>>())?;
        let ty = |v: bool| if v { expr::Ty::Vec } else { expr::Ty::Num };
        let vars: Vec<(&str, expr::Ty)> = p
            .slots
            .iter()
            .zip(&names)
            .map(|(s, n)| (n.as_str(), ty(s.vec)))
            .collect();
        let (mut targets, mut cols) = (vec![], vec![]);
        for (k, (name, _)) in ATTRS.iter().enumerate() {
            if let Some(s) = p
                .slots
                .iter()
                .find(|s| s.write && s.thing.is_none() && s.key == *name)
            {
                let X::A(value) = cx.env.remove(&s.var)? else {
                    return None;
                };
                cols.push(k);
                targets.push((["t0", "t1", "t2", "t3"][k], ty(s.vec)));
                cx.out.push(Stmt {
                    name: format!("t{k}"),
                    col: 0,
                    assign: Assign::Set,
                    value,
                    value_col: 0,
                });
            }
        }
        let prog = expr::compile(&cx.out, &vars, &targets).ok()?;
        let vars = p
            .slots
            .iter()
            .enumerate()
            .filter(|(i, _)| prog.reads(*i))
            .map(|(i, s)| {
                (
                    i,
                    if s.thing.is_none() {
                        ATTRS.iter().position(|a| a.0 == s.key)
                    } else {
                        None
                    },
                )
            })
            .collect();
        let index = p
            .slots
            .iter()
            .position(|s| s.thing.is_none() && s.key == "i")
            .filter(|i| prog.reads(*i));
        Some(Flat {
            prog,
            vars,
            index,
            cols,
        })
    }
    /// Operations per vertex.
    pub fn ops(&self) -> usize {
        self.prog.len()
    }
    /// Run for `n` vertices, the first of which is number `first`. `at(slot)` is the value of a slot that is not a
    /// column; `cols` by [`ATTRS`]; written columns go to `out` one after the other.
    pub fn run(
        &self,
        first: usize,
        n: usize,
        slots: usize,
        at: impl Fn(usize) -> [f64; 3],
        cols: [&[f32]; 4],
        out: &mut [f32],
    ) {
        let mut regs = self.prog.regs::<LANES>();
        let mut vars = vec![[[0.0f32; LANES]; 3]; slots];
        for (s, c) in &self.vars {
            if c.is_none() && Some(*s) != self.index {
                let v = at(*s);
                (0..3).for_each(|k| vars[*s][k] = [v[k] as f32; LANES]);
            }
        }
        let wide: Vec<usize> = self
            .prog
            .outs
            .iter()
            .map(|o| ATTRS[self.cols[o.target]].1 as usize)
            .collect();
        for a in (0..n).step_by(LANES) {
            let m = LANES.min(n - a);
            for (s, c) in &self.vars {
                if let Some(c) = c {
                    let w = ATTRS[*c].1 as usize;
                    for (l, p) in cols[*c][a * w..(a + m) * w].chunks_exact(w).enumerate() {
                        (0..w).for_each(|k| vars[*s][k][l] = p[k]);
                    }
                }
            }
            if let Some(i) = self.index {
                (0..m).for_each(|l| vars[i][0][l] = (first + a + l) as f32);
            }
            self.prog.run(&vars, &mut regs);
            let mut base = 0;
            for (k, w) in wide.iter().enumerate() {
                let v = self.prog.out(&regs, k);
                for (l, o) in out[base + a * w..base + (a + m) * w]
                    .chunks_exact_mut(*w)
                    .enumerate()
                {
                    (0..*w).for_each(|k| o[k] = v[k][l]);
                }
                base += n * w;
            }
        }
    }
}
